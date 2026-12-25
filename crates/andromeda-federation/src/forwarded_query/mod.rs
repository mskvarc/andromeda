//! Per-block narrowing of a client's query parameters (clauses 4.3.6.1,
//! 4.3.6.3, 5.7.1.4, 5.7.2.4, 5.7.3.4 and 5.7.4.4).
//!
//! Clause 4.3.6.1 makes the broker responsible for respecting every constraint
//! a registration declares when it issues a distributed request: the forwarded
//! request names only the entity types, identifiers and attributes the
//! registration covers, and only the `datasetId`s it lists, because the source
//! cannot tell that a registration triggered the request and so cannot enforce
//! those constraints itself. Clause 4.3.6.3 makes each information block a
//! self-contained coverage statement, so the narrowing is per block: one
//! registration produces a forwarded query for each of its blocks that covers
//! part of the request, never a single query carrying the union of every block.
//! A block that narrows its types to different identifiers produces one for each
//! such constraint, since clause 5.12 matches an entry of it by its own type
//! together with its own `id` or `idPattern`.
//! The `datasetId` is a member of the registration, so every block's query names
//! the same ones. The rest of the client's parameters travel unchanged, except
//! the filters that read attributes, which clauses 5.7.2.4 and 5.7.4.4 remove
//! under split entities so they can be applied once to the aggregated result,
//! and beside one of them the `datasetId`s, which those clauses keep the
//! instances of afterwards.
//! The clause 4.15 language filter never travels. It chooses the language the
//! returned Attributes are written in (clauses 5.7.1.5 and 5.7.2.5), and this
//! broker writes them all once the answers are merged. A source applying it
//! would answer a `LanguageProperty` as the text of one language, which leaves
//! the filters, the group keys and the aggregates taken here another value than
//! the one recorded.
//! A query's Linked Entities are walked by this broker once the sources have
//! answered (clause 4.5.23), so its `join` travels only beside a `q` that
//! crosses a Relationship, which a source cannot read without one. The query this
//! broker makes for a Linked Entity has its levels walked by the source, and names the
//! traversal that is left.

use crate::{
    error::FederationError,
    forwarded_names::ForwardedNames,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::{
        block_footprint::{AttrCoverage, BlockSelection},
        block_queries::BlockQueries,
        client_query::ClientQuery,
        dataset_ids::dataset_ids_parameter,
        registration_forwarding::RegistrationForwarding,
    },
    source_paging::{SourcePage, TemporalAnswer},
    source_walk::SOURCE_PAGE_SIZE,
    split_entities::SplitEntities,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::{ContextSourceRegistration, dataset_overlap::DatasetOverlap, info::RegistrationInfo};
use std::num::NonZeroU32;
use url::form_urlencoded;

pub mod block_footprint;
pub(crate) mod block_queries;
pub(crate) mod client_purge;
pub mod client_query;
mod covered_types;
pub(crate) mod dataset_ids;
pub(crate) mod entity_map_creation;
mod filter_parameters;
pub(crate) mod id_chunks;
pub(crate) mod purge_selection;
mod purged_members;
mod registration_forwarding;
pub(crate) mod registration_purges;
mod temporal_parameters;

/// The `options` token asking a source for its system-generated attributes
/// (clause 4.8; Table 6.3.11-1).
const SYS_ATTRS_OPTION: &str = "sysAttrs";

/// The query string one registration is sent: the client's parameters,
/// narrowed to what the registration covers and to what the split-entities
/// policy lets travel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForwardedQuery {
    /// The parameters in the order they are written.
    pairs: Vec<(ForwardedParameter, String)>,
}

impl ForwardedQuery {
    /// Narrow `client` to `registration`, the forwarded queries of every information
    /// block that covers part of the request; an empty result when no block
    /// covers any of the types, identifiers or attributes the client asked for,
    /// or when the registration lists none of the `datasetId`s the client named,
    /// in which case the registration has nothing to answer. `source_page` is
    /// requested when a durable range consumer must walk the complete source
    /// result set, and `answer` is the representation a temporal source is
    /// asked for. Identical block queries are collapsed so a source is
    /// contacted once for the same request.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a client type or attribute
    /// cannot be expanded against the request context.
    pub(crate) async fn for_registration(
        client: ClientQuery<'_>,
        registration: &ContextSourceRegistration,
        split: SplitEntities,
        source_page: Option<SourcePage>,
        answer: TemporalAnswer,
        names: &ForwardedNames<'_>,
    ) -> Result<BlockQueries, FederationError> {
        let mut queries = BlockQueries::default();
        let datasets = registration.coverage.dataset_overlap(client.forwarded_dataset_ids(split));
        if !datasets.matches() {
            return Ok(queries);
        }
        let forwarding = RegistrationForwarding {
            client,
            datasets,
            split,
            source_page,
            answer,
            names,
        };
        let selectors = client.selectors();
        let offered = |(_, block): &(usize, &RegistrationInfo)| answer.is_offered_by(block, client);
        for (place, block) in registration.coverage.information.iter().enumerate().filter(offered) {
            for selector in selectors.iter() {
                for query in forwarding.for_block(selector, block).await? {
                    queries.push(query, place);
                }
            }
        }
        Ok(queries)
    }

    /// Write the page `source_page` asks each source for, leaving out a zero
    /// offset, or the page-size hint of a walk that follows `next` to the end.
    fn push_source_page(&mut self, source_page: Option<SourcePage>) {
        match source_page {
            Some(page) => {
                self.push(ForwardedParameter::Limit, page.limit.to_string());
                if page.offset > 0 {
                    self.push(ForwardedParameter::Offset, page.offset.to_string());
                }
            }
            // The page-size hint of a walk that follows the source's `next`
            // pointers to the end of its answer (clause 5.5.9.1).
            None => self.push(ForwardedParameter::Limit, SOURCE_PAGE_SIZE.to_string()),
        }
    }

    /// The value of one parameter, when it is written.
    #[must_use]
    pub fn value_of(&self, parameter: ForwardedParameter) -> Option<&str> {
        self.pairs.iter().find(|(name, _)| *name == parameter).map(|(_, value)| value.as_str())
    }

    /// Every written parameter with its value, in the order they are written.
    pub(crate) fn parameters(&self) -> impl Iterator<Item = (ForwardedParameter, &str)> {
        self.pairs.iter().map(|(parameter, value)| (*parameter, value.as_str()))
    }

    /// The `application/x-www-form-urlencoded` rendering the forwarded URL carries.
    #[must_use]
    pub fn to_query_string(&self) -> String {
        let mut serializer = form_urlencoded::Serializer::new(String::new());
        for (parameter, value) in &self.pairs {
            serializer.append_pair(&parameter.to_string(), value);
        }
        serializer.finish()
    }

    /// Append one parameter after the ones already written.
    fn push(&mut self, parameter: ForwardedParameter, value: String) {
        self.pairs.push((parameter, value));
    }

    /// Append `parameter` only when `value` is present.
    fn push_optional(&mut self, parameter: ForwardedParameter, value: Option<String>) {
        if let Some(value) = value {
            self.push(parameter, value);
        }
    }

    /// Write the entity selection one block contributes: the identifiers it
    /// narrows to or supplies, then the type, then the id pattern.
    fn push_selection(&mut self, selection: BlockSelection) {
        if !selection.ids.is_empty() {
            self.push(
                ForwardedParameter::Id,
                selection.ids.iter().map(Identifier::as_str).collect::<Vec<_>>().join(","),
            );
        }
        if let Some(entity_type) = selection.entity_type {
            self.push(ForwardedParameter::Type, entity_type.to_string());
        }
        self.push_optional(ForwardedParameter::IdPattern, selection.id_pattern.as_ref().map(ToString::to_string));
    }

    /// Write the attribute list one block contributes, answering `false` when
    /// the block declares attribute names and covers none of the ones the client
    /// asked for, so the block has nothing to answer.
    fn push_block_attrs(&mut self, coverage: AttrCoverage) -> bool {
        match coverage {
            AttrCoverage::Uncovered => false,
            AttrCoverage::Omit => true,
            AttrCoverage::Write(names) => {
                self.push(ForwardedParameter::Attrs, names.iter().map(AttributeName::as_str).collect::<Vec<_>>().join(","));
                true
            }
        }
    }

    /// Write the `datasetId`s the registration is asked for comma-separated;
    /// none writes nothing.
    fn push_dataset_ids(&mut self, datasets: DatasetOverlap<'_>) {
        self.push_optional(ForwardedParameter::DatasetId, dataset_ids_parameter(datasets));
    }

    /// Ask the source for its system-generated attributes, whatever the client
    /// asked for.
    ///
    /// Clause 4.5.5.3 settles two holders' instances of one `datasetId` by the
    /// most recent `modifiedAt` when no `observedAt` tells them apart, and a
    /// source writes `modifiedAt` only when asked (clause 4.8), so every
    /// forwarded read asks; the merged result is written once, under the
    /// client's own `sysAttrs`. Clause 4.3.6.1: every source supports the
    /// normalized representation and the broker renders the merged result
    /// itself, so no other `options` token is forwarded.
    fn push_system_attributes(&mut self) {
        self.push(ForwardedParameter::Options, SYS_ATTRS_OPTION.to_string());
    }

    /// The clause 4.5.23 traversal continuation of a Linked Entity retrieval.
    fn push_traversal(&mut self, join: Option<String>, join_level: Option<NonZeroU32>, contained_by: Option<&[Identifier]>) {
        self.push_optional(ForwardedParameter::Join, join);
        self.push_optional(ForwardedParameter::JoinLevel, join_level.map(|level| level.to_string()));
        if let Some(held) = contained_by.filter(|held| !held.is_empty()) {
            self.push(
                ForwardedParameter::ContainedBy,
                held.iter().map(Identifier::as_str).collect::<Vec<_>>().join(","),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        forwarded_names::ForwardedNames,
        forwarded_parameter::ForwardedParameter,
        forwarded_query::{
            ForwardedQuery,
            client_purge::ClientPurge,
            client_query::{ClientQuery, TemporalTraversal},
            purge_selection::PurgeSelection,
        },
        forwarding_context::Rewording,
        source_paging::{SourcePage, TemporalAnswer},
        split_entities::SplitEntities,
        term_resolver::TermResolver,
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use andromeda_ngsi_ld_query::{
        entity_constraint::EntityConstraint,
        name_stage::Written,
        projection::purge::{DatasetPurgeScope, PurgeMode},
    };
    use andromeda_ngsi_ld_request::{
        entity::GetEntityParams,
        query::{
            entity::parameters::EntityQueryParameters,
            temporal::{TemporalQueryParameters, retrieve_parameters::TemporalRetrieveParameters},
        },
    };
    use sonic_rs::{Value, json};

    fn registration(information: &Value) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": information,
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    fn entity_query(raw: &str) -> EntityQueryParameters {
        serde_urlencoded::from_str(raw).expect("valid entity query")
    }

    fn temporal_query(raw: &str) -> TemporalQueryParameters {
        serde_urlencoded::from_str(raw).expect("valid temporal query")
    }

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("valid URI")
    }

    fn temporal_retrieve<'a>(id: &'a Identifier, params: &'a TemporalQueryParameters, traversal: TemporalTraversal) -> ClientQuery<'a> {
        ClientQuery::TemporalRetrieve { id, params, traversal }
    }

    fn strings(queries: &[ForwardedQuery]) -> Vec<String> {
        queries.iter().map(ForwardedQuery::to_query_string).collect()
    }

    /// An engine that resolves only what is embedded, never the network.
    fn offline_engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("engine builds")
    }

    /// Narrow `client` under the core context, where every term equals the last segment of its IRI.
    async fn narrow(client: ClientQuery<'_>, registration: &ContextSourceRegistration, split: SplitEntities) -> Vec<ForwardedQuery> {
        narrow_answering(client, registration, split, TemporalAnswer::AsRequested).await
    }

    /// Narrow `client` under the core context, a temporal source asked to answer as `answer` says.
    async fn narrow_answering(
        client: ClientQuery<'_>,
        registration: &ContextSourceRegistration,
        split: SplitEntities,
        answer: TemporalAnswer,
    ) -> Vec<ForwardedQuery> {
        let engine = offline_engine();
        let context = ContextSpec::none();
        let resolver = TermResolver::new(&engine, &context);
        let names = ForwardedNames::prepare(&engine, &resolver, &context, Rewording::AsInbound)
            .await
            .expect("the forwarding context processes");
        ForwardedQuery::for_registration(client, registration, split, None, answer, &names)
            .await
            .expect("narrowing succeeds")
            .into_queries()
            .collect()
    }

    /// Narrow `client` for a durable source page under the core context.
    async fn narrow_on_page(client: ClientQuery<'_>, registration: &ContextSourceRegistration, split: SplitEntities, page: SourcePage) -> Vec<ForwardedQuery> {
        let engine = offline_engine();
        let context = ContextSpec::none();
        let resolver = TermResolver::new(&engine, &context);
        let names = ForwardedNames::prepare(&engine, &resolver, &context, Rewording::AsInbound)
            .await
            .expect("the forwarding context processes");
        ForwardedQuery::for_registration(client, registration, split, Some(page), TemporalAnswer::AsRequested, &names)
            .await
            .expect("narrowing succeeds")
            .into_queries()
            .collect()
    }

    /// Narrow `client` under an inline `@context` that aliases its terms to unrelated IRIs, so the compact term differs from the IRI's last segment.
    async fn narrow_aliased(
        client: ClientQuery<'_>,
        registration: &ContextSourceRegistration,
        split: SplitEntities,
        body_context: JsonLiteral,
    ) -> Vec<ForwardedQuery> {
        let engine = offline_engine();
        let context = ContextSpec::from_body(body_context);
        let resolver = TermResolver::new(&engine, &context);
        let names = ForwardedNames::prepare(&engine, &resolver, &context, Rewording::AsInbound)
            .await
            .expect("the forwarding context processes");
        ForwardedQuery::for_registration(client, registration, split, None, TemporalAnswer::AsRequested, &names)
            .await
            .expect("narrowing succeeds")
            .into_queries()
            .collect()
    }

    const VEHICLE: &str = "https://uri.etsi.org/ngsi-ld/default-context/Vehicle";
    const DEVICE: &str = "https://uri.etsi.org/ngsi-ld/default-context/Device";
    const OTHER: &str = "https://uri.etsi.org/ngsi-ld/default-context/Other";
    const SPEED: &str = "https://uri.etsi.org/ngsi-ld/default-context/speed";
    const FUEL: &str = "https://uri.etsi.org/ngsi-ld/default-context/fuel";
    const VEHICLE_X: &str = "urn:ngsi-ld:Vehicle:X";

    /// The IRIs an aliased vocabulary expands its terms to, unrelated to the
    /// terms' last segments so the engine and the last-segment heuristic differ.
    const ALIASED_SPEED: &str = "https://example.org/vocab/speed";
    const ALIASED_VEHICLE: &str = "https://example.org/vocab/Vehicle";

    /// The `@context` body that spells the aliased IRIs `spd` and `Veh`.
    fn aliased_context() -> JsonLiteral {
        JsonLiteral::admit(&json!({ "spd": ALIASED_SPEED, "Veh": ALIASED_VEHICLE }).to_string()).expect("an admissible literal")
    }

    /// Clauses 4.3.6.1 and 4.3.6.3: an exclusive block names one entity and its
    /// attributes, so a client asking only for the type still has the block's id
    /// and attribute added to the forwarded request.
    #[tokio::test]
    async fn an_exclusive_block_forwards_its_id_and_attribute_for_a_type_only_query() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let query = entity_query("type=Vehicle");
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec!["id=urn%3Angsi-ld%3AVehicle%3AX&type=Vehicle&limit=1000&attrs=speed&options=sysAttrs".to_string()]
        );
    }

    /// Clause 4.3.6.3: two blocks each cover a different type and attribute, so
    /// each forwards its own query, never one query carrying the union, which
    /// would ask a source for a cross-product it never registered.
    #[tokio::test]
    async fn two_blocks_forward_two_queries_without_a_cross_product() {
        let reg = registration(&json!([
            {"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]},
            {"entities": [{"type": DEVICE}], "propertyNames": [FUEL]}
        ]));
        let forwarded = narrow(ClientQuery::EntityQuery(&entity_query("")), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec![
                "type=Vehicle&limit=1000&attrs=speed&options=sysAttrs".to_string(),
                "type=Device&limit=1000&attrs=fuel&options=sysAttrs".to_string()
            ]
        );
    }

    /// A block declaring an attribute the client did not ask for covers nothing
    /// requested, so it produces no forwarded query.
    #[tokio::test]
    async fn a_block_whose_attributes_the_client_did_not_request_yields_no_query() {
        let block = registration(&json!([{"propertyNames": [SPEED]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&entity_query("attrs=fuel")), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// A block covering none of the requested types produces no forwarded query.
    #[tokio::test]
    async fn a_block_covering_none_of_the_requested_types_yields_no_query() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&entity_query("type=Device")), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// A block that declares no attribute names covers every attribute, so the
    /// client's attribute list travels unchanged.
    #[tokio::test]
    async fn a_type_only_block_forwards_the_client_attributes_unchanged() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = entity_query("type=Vehicle&attrs=speed,fuel");
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Vehicle"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("speed,fuel"));
    }

    /// A block constraining identifiers by pattern forwards that pattern when the
    /// client named no identifier of its own.
    #[tokio::test]
    async fn a_block_constraining_ids_by_pattern_forwards_that_pattern() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:.*"}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&entity_query("")), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::IdPattern), Some("urn:ngsi-ld:Vehicle:.*"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Vehicle"));
    }

    /// Clause 5.12, fourth bullet: a client pattern matches a block only
    /// through an `id` it matches, so a block registering another `id` is not
    /// asked, and one registering a matching `id` is asked for that one entity.
    #[tokio::test]
    async fn a_client_pattern_reaches_only_the_blocks_whose_registered_id_it_matches() {
        let query = entity_query("type=Vehicle&idPattern=urn:ngsi-ld:Vehicle:1.*");
        let other = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &other, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());

        let matching = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:12"}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &matching, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Id), Some("urn:ngsi-ld:Vehicle:12"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::IdPattern), None);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Vehicle"));
    }

    /// Clause 5.12, first and fifth bullets: a block constraining the
    /// identifier not at all, by a pattern of its own, or naming no entity
    /// selector at all may hold an entity any pattern matches.
    #[tokio::test]
    async fn a_client_pattern_reaches_a_block_registering_a_pattern_or_no_identifier() {
        let query = entity_query("type=Vehicle&idPattern=urn:ngsi-ld:Vehicle:1.*");
        for information in [
            json!([{"entities": [{"type": VEHICLE, "idPattern": "urn:ngsi-ld:Fleet:.*"}]}]),
            json!([{"entities": [{"type": VEHICLE}]}]),
            json!([{"propertyNames": [SPEED]}]),
        ] {
            let block = registration(&information);
            let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
            pretty_assertions::assert_eq!(forwarded.len(), 1, "{information}");
            pretty_assertions::assert_eq!(
                forwarded[0].value_of(ForwardedParameter::IdPattern),
                Some("urn:ngsi-ld:Vehicle:1.*"),
                "{information}"
            );
        }
    }

    /// Clause 5.12: one `EntityInfo` of a block matching is enough, and only
    /// the blocks with one are asked.
    #[tokio::test]
    async fn a_client_pattern_is_decided_per_entity_selector_and_per_block() {
        let query = entity_query("idPattern=urn:ngsi-ld:Vehicle:1.*");
        let block = registration(&json!([
            {"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}, {"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:12"}], "propertyNames": [SPEED]},
            {"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:8"}], "propertyNames": [FUEL]}
        ]));
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("speed"));
    }

    /// Clause 5.2.8: a registered `id` takes precedence over the `idPattern`
    /// beside it, so the client pattern is matched against the `id` alone.
    #[tokio::test]
    async fn a_client_pattern_is_matched_against_a_registered_id_before_the_pattern_beside_it() {
        let query = entity_query("type=Vehicle&idPattern=urn:ngsi-ld:Vehicle:1.*");
        let block = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7", "idPattern": ".*"}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// Clause 5.7.4.4 matches a temporal query against registrations as clause
    /// 5.7.2.4 does an entity query.
    #[tokio::test]
    async fn a_temporal_client_pattern_skips_a_block_whose_registered_id_it_does_not_match() {
        let query = temporal_query("type=Vehicle&idPattern=urn:ngsi-ld:Vehicle:1.*&timerel=after&timeAt=2024-01-01T00:00:00Z");
        let other = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:7"}]}]));
        let forwarded = narrow(ClientQuery::TemporalQuery(&query), &other, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
        let matching = registration(&json!([{"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:12"}]}]));
        let forwarded = narrow(ClientQuery::TemporalQuery(&query), &matching, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
    }

    /// The type, identifiers and pattern each query for `client` names.
    async fn selected(client: ClientQuery<'_>, registration: &ContextSourceRegistration) -> Vec<(Option<String>, Option<String>, Option<String>)> {
        let forwarded = narrow(client, registration, SplitEntities::Complete).await;
        let value = |query: &ForwardedQuery, parameter| query.value_of(parameter).map(str::to_owned);
        forwarded
            .iter()
            .map(|query| {
                (
                    value(query, ForwardedParameter::Type),
                    value(query, ForwardedParameter::Id),
                    value(query, ForwardedParameter::IdPattern),
                )
            })
            .collect()
    }

    /// A selection by type, identifiers and pattern, an empty one left out.
    fn selection(entity_type: &str, ids: &str, pattern: &str) -> (Option<String>, Option<String>, Option<String>) {
        let written = |value: &str| (!value.is_empty()).then(|| value.to_owned());
        (written(entity_type), written(ids), written(pattern))
    }

    /// Clause 5.12 matches an entry by its own type together with its own
    /// `idPattern`, so a query names the pattern of the type it asks for, and types
    /// under different patterns are asked for apart, in a temporal query too.
    #[tokio::test]
    async fn each_type_is_asked_for_by_its_own_pattern() {
        let block = registration(&json!([{"entities": [
            {"type": VEHICLE, "idPattern": "urn:v:.*"},
            {"type": DEVICE, "idPattern": "urn:d:.*"},
            {"type": OTHER, "idPattern": "urn:v:.*"}
        ]}]));
        for (asked, expected) in [
            ("type=Vehicle", vec![selection("Vehicle", "", "urn:v:.*")]),
            ("type=Device", vec![selection("Device", "", "urn:d:.*")]),
            ("type=Other,Vehicle", vec![selection("Other,Vehicle", "", "urn:v:.*")]),
            (
                "type=Device,Vehicle",
                vec![selection("Vehicle", "", "urn:v:.*"), selection("Device", "", "urn:d:.*")],
            ),
            (
                "attrs=speed",
                vec![selection("Vehicle,Other", "", "urn:v:.*"), selection("Device", "", "urn:d:.*")],
            ),
            ("type=*", vec![selection("*", "", "urn:v:.*"), selection("*", "", "urn:d:.*")]),
            ("type=Device&idPattern=urn:d:1.*", vec![selection("Device", "", "urn:d:1.*")]),
        ] {
            let query = entity_query(asked);
            pretty_assertions::assert_eq!(selected(ClientQuery::EntityQuery(&query), &block).await, expected, "{asked}");
            let query = temporal_query(&format!("{asked}&timerel=before&timeAt=2030-01-01T00:00:00Z"));
            pretty_assertions::assert_eq!(selected(ClientQuery::TemporalQuery(&query), &block).await, expected, "temporal {asked}");
        }
    }

    /// Clause 5.12: an entry without an `id` or `idPattern` registers every entity
    /// of its types, whatever the entries beside it name. Identifiers of several
    /// types travel in one request.
    #[tokio::test]
    async fn a_type_registered_whole_is_narrowed_by_no_other_entry() {
        let block = registration(&json!([{"entities": [
            {"type": VEHICLE, "id": VEHICLE_X},
            {"type": DEVICE},
            {"type": DEVICE, "id": "urn:d:1"},
            {"type": OTHER, "id": "urn:o:1", "idPattern": "urn:o:.*"},
            {"type": VEHICLE, "idPattern": "urn:v:.*"}
        ]}]));
        for (asked, expected) in [
            ("type=Device", vec![selection("Device", "", "")]),
            ("type=Other", vec![selection("Other", "urn:o:1", "")]),
            ("type=Vehicle", vec![selection("Vehicle", VEHICLE_X, ""), selection("Vehicle", "", "urn:v:.*")]),
            (
                "attrs=speed",
                vec![
                    selection("Vehicle,Other", &format!("{VEHICLE_X},urn:o:1"), ""),
                    selection("Device", "", ""),
                    selection("Vehicle", "", "urn:v:.*"),
                ],
            ),
            ("type=*", vec![selection("*", "", "")]),
        ] {
            let query = entity_query(asked);
            pretty_assertions::assert_eq!(selected(ClientQuery::EntityQuery(&query), &block).await, expected, "{asked}");
        }
    }

    /// An entity of both types of a conjunction is registered by the entries of
    /// either (clause 5.12), so they alone supply the patterns it is asked for by.
    #[tokio::test]
    async fn a_conjunction_is_asked_for_by_the_entries_of_its_types() {
        let block = registration(&json!([
            {"entities": [
                {"type": OTHER, "idPattern": "urn:o:.*"},
                {"type": VEHICLE, "idPattern": "urn:v:.*"},
                {"type": DEVICE, "idPattern": "urn:d:.*"}
            ]},
            {"entities": [{"type": OTHER}]}
        ]));
        let query = entity_query("type=(Vehicle;Device)");
        pretty_assertions::assert_eq!(
            selected(ClientQuery::EntityQuery(&query), &block).await,
            [selection("(Vehicle;Device)", "", "urn:v:.*"), selection("(Vehicle;Device)", "", "urn:d:.*"),]
        );
    }

    /// Clause 5.12 judges each alternative of a type selection on its own: an entry
    /// matches a conjunction by naming all of its types, and a type by naming it.
    #[tokio::test]
    async fn an_alternation_is_narrowed_to_the_conjunctions_and_types_a_block_registers() {
        let query = entity_query("type=(Vehicle;Device),Other");
        for (entities, expected) in [
            (
                json!([{"type": [VEHICLE, DEVICE]}, {"type": OTHER}]),
                vec![selection("(Vehicle;Device),Other", "", "")],
            ),
            (json!([{"type": OTHER}]), vec![selection("Other", "", "")]),
            (json!([{"type": [VEHICLE, DEVICE]}]), vec![selection("(Vehicle;Device)", "", "")]),
            (json!([{"type": VEHICLE}, {"type": DEVICE}]), vec![]),
            (
                json!([{"type": [VEHICLE, DEVICE], "idPattern": "urn:b:.*"}, {"type": OTHER, "id": "urn:o:1"}]),
                vec![selection("(Vehicle;Device)", "", "urn:b:.*"), selection("Other", "urn:o:1", "")],
            ),
        ] {
            let block = registration(&json!([{"entities": entities}]));
            pretty_assertions::assert_eq!(selected(ClientQuery::EntityQuery(&query), &block).await, expected, "{entities}");
        }
    }

    /// Clauses 4.3.6.1 and 5.12: a client's pattern that matches a registered `id`
    /// leaves that one entity to ask for. It stands for a registered pattern, and for
    /// a type registered whole.
    #[tokio::test]
    async fn a_client_pattern_is_narrowed_to_the_registered_identifiers_it_matches() {
        let block = registration(&json!([{"entities": [
            {"type": VEHICLE, "id": "urn:v:1"},
            {"type": VEHICLE, "id": "urn:w:1"},
            {"type": DEVICE, "id": "urn:v:2"},
            {"type": DEVICE, "idPattern": "urn:.*"},
            {"type": OTHER}
        ]}]));
        for (asked, expected) in [
            ("type=Vehicle&idPattern=urn:v:.*", vec![selection("Vehicle", "urn:v:1", "")]),
            ("type=Device&idPattern=urn:v:.*", vec![selection("Device", "", "urn:v:.*")]),
            ("type=Vehicle&idPattern=urn:x:.*", vec![]),
            (
                "attrs=speed&idPattern=urn:v:.*",
                vec![selection("Vehicle", "urn:v:1", ""), selection("Device,Other", "", "urn:v:.*")],
            ),
        ] {
            let query = entity_query(asked);
            pretty_assertions::assert_eq!(selected(ClientQuery::EntityQuery(&query), &block).await, expected, "{asked}");
        }
    }

    /// Clause 5.7.2.4: under split entities the client's value, geo, scope and
    /// attribute filters are removed before forwarding, and with them the
    /// `datasetId`s, which keep instances only once the filters are decided, but
    /// the block's declared attribute names still travel as a registration
    /// constraint.
    #[tokio::test]
    async fn split_entities_drop_the_client_filters_but_keep_the_block_attributes() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]}]));
        let query = entity_query(
            "type=Vehicle&q=speed%3E50&georel=near%3BmaxDistance%3D%3D1000&geometry=Point&coordinates=%5B8.0%2C44.0%5D&scopeQ=%2FMadrid&attrs=fuel&csf=mode%3D%3D%22inclusive%22&datasetId=%40none",
        );
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Split).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        let written = forwarded[0].to_query_string();
        for stripped in ["q=", "georel", "geometry", "coordinates", "scopeQ", "fuel"] {
            assert!(!written.contains(stripped), "{stripped} must be stripped under split entities: {written}");
        }
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Vehicle"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("speed"));
        // The filter is written back in its canonical clause 4.9 text: a bare
        // token is a string literal, spelled as one.
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Csf), Some("mode==\"inclusive\""));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::DatasetId), None);
    }

    /// Without split entities every filter is forwarded for remote application,
    /// the geo-query spelled back as its four clause 4.10 members.
    #[tokio::test]
    async fn complete_entities_forward_the_value_geo_scope_and_source_filters() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = entity_query(
            "type=Vehicle&q=speed%3E50&georel=near%3BmaxDistance%3D%3D1000&geometry=Point&coordinates=%5B8.0%2C44.0%5D&geoproperty=location&scopeQ=%2FMadrid&attrs=speed&csf=mode%3D%3D%22inclusive%22&options=sysAttrs",
        );
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        let forwarded = &forwarded[0];
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Q), Some("speed>50"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Georel), Some("near;maxDistance==1000"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Geometry), Some("Point"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Coordinates), Some("[8.0,44.0]"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Geoproperty), Some("location"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::ScopeQ), Some("/Madrid"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Attrs), Some("speed"));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Csf), Some("mode==\"inclusive\""));
        pretty_assertions::assert_eq!(forwarded.value_of(ForwardedParameter::Options), Some("sysAttrs"));
    }

    /// Clause 4.3.6.1: sources answer in the normalized representation and the
    /// broker renders the merged result, so a representation choice is never
    /// forwarded; the only `options` token a forwarded read carries is the
    /// system-attribute request every one of them makes.
    #[tokio::test]
    async fn a_representation_choice_is_never_forwarded() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = entity_query("type=Vehicle&format=keyValues&options=concise");
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Vehicle&limit=1000&options=sysAttrs".to_string()]);
    }

    /// Clause 4.5.5.3 settles conflicting instances without `observedAt` by
    /// their `modifiedAt`, which a source writes only when asked (clause 4.8),
    /// so a query and a retrieval ask for the system-generated attributes
    /// although the client did not.
    #[tokio::test]
    async fn every_forwarded_entity_read_asks_for_system_attributes() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}]}]));
        let query = entity_query("type=Vehicle");
        let queried = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete).await;
        let split = narrow(ClientQuery::EntityQuery(&query), &block, SplitEntities::Split).await;
        let params = GetEntityParams::default();
        let id: Identifier = VEHICLE_X.parse().expect("an identifier");
        let retrieved = narrow(ClientQuery::EntityRetrieve { id: &id, params: &params }, &block, SplitEntities::Complete).await;
        for forwarded in [queried, split, retrieved] {
            pretty_assertions::assert_eq!(forwarded.len(), 1);
            pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Options), Some("sysAttrs"));
        }
    }

    /// Clauses 5.7.1.5 and 5.7.2.5 convert the Attributes an operation returns,
    /// which this broker writes, so a source is asked for the language map in
    /// every read, split or not.
    #[tokio::test]
    async fn no_forwarded_read_carries_the_language_filter() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}]}]));
        let id = uri(VEHICLE_X);
        let query = entity_query("type=Vehicle&lang=nl");
        let retrieval: GetEntityParams = serde_urlencoded::from_str("lang=nl").expect("valid retrieve parameters");
        let temporal = temporal_query("type=Vehicle&lang=nl&timerel=after&timeAt=2024-01-01T00:00:00Z");
        for client in [
            ClientQuery::EntityQuery(&query),
            ClientQuery::EntityRetrieve { id: &id, params: &retrieval },
            ClientQuery::TemporalQuery(&temporal),
            temporal_retrieve(&id, &temporal, TemporalTraversal::WalkedHere),
        ] {
            for split in [SplitEntities::Complete, SplitEntities::Split] {
                let forwarded = strings(&narrow(client, &block, split).await);
                assert!(!forwarded.is_empty() && forwarded.iter().all(|query| !query.contains("lang")), "{forwarded:?}");
            }
        }
    }

    #[tokio::test]
    async fn an_explicit_source_page_replaces_the_post_merge_window() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = entity_query("type=Vehicle&limit=20&offset=10");
        let forwarded = narrow_on_page(
            ClientQuery::EntityQuery(&query),
            &block,
            SplitEntities::Complete,
            SourcePage { limit: 250, offset: 750 },
        )
        .await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Vehicle&limit=250&offset=750&options=sysAttrs".to_string()]);
    }

    /// Two identical blocks produce the same forwarded query, which is issued
    /// once: a source is not contacted twice for the same request.
    #[tokio::test]
    async fn identical_block_queries_are_deduplicated() {
        let reg = registration(&json!([{"entities": [{"type": VEHICLE}]}, {"entities": [{"type": VEHICLE}]}]));
        let forwarded = narrow(ClientQuery::EntityQuery(&entity_query("type=Vehicle")), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Vehicle&limit=1000&options=sysAttrs".to_string()]);
    }

    /// A POST query naming `selectors`, whose flat members are the flattened
    /// summary the body conversion leaves.
    fn union_query(selectors: Vec<EntityConstraint<Written>>) -> EntityQueryParameters {
        let mut query = entity_query("");
        query.entity_selectors = selectors;
        query
    }

    fn typed(raw: &str) -> EntityConstraint<Written> {
        EntityConstraint {
            type_selection: Some(raw.parse().expect("valid type expression")),
            ..EntityConstraint::default()
        }
    }

    /// Clause 5.2.33: a block is asked only for the selectors of the union it
    /// covers, so a block registered for `Device` alone yields the `Device`
    /// query and nothing for `Vehicle`.
    #[tokio::test]
    async fn a_block_is_asked_only_for_the_selectors_it_covers() {
        let reg = registration(&json!([{"entities": [{"type": DEVICE}]}]));
        let query = union_query(vec![typed("Vehicle"), typed("Device")]);
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Device&limit=1000&options=sysAttrs".to_string()]);
    }

    /// A block covering both selectors is asked once per selector, since a GET
    /// cannot express their union.
    #[tokio::test]
    async fn a_block_covering_two_selectors_is_asked_once_for_each() {
        let reg = registration(&json!([{"entities": [{"type": VEHICLE}, {"type": DEVICE}]}]));
        let query = union_query(vec![typed("Vehicle"), typed("Device")]);
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec![
                "type=Vehicle&limit=1000&options=sysAttrs".to_string(),
                "type=Device&limit=1000&options=sysAttrs".to_string()
            ]
        );
    }

    /// Two selectors that narrow to the same request collapse to one query.
    #[tokio::test]
    async fn selectors_narrowing_to_the_same_request_are_asked_once() {
        let reg = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = union_query(vec![typed("Vehicle"), typed("Vehicle")]);
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Vehicle&limit=1000&options=sysAttrs".to_string()]);
    }

    /// A registration matching none of the selectors yields no query, so no
    /// request is sent to its source.
    #[tokio::test]
    async fn a_block_covering_none_of_the_selectors_yields_no_query() {
        let reg = registration(&json!([{"entities": [{"type": OTHER}]}]));
        let query = union_query(vec![typed("Vehicle"), typed("Device")]);
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// The identifier and the type of one selector are decided together: a
    /// block registering the identifier under another type is not asked.
    #[tokio::test]
    async fn a_selector_pairs_its_identifier_with_its_own_type() {
        let reg = registration(&json!([{"entities": [{"type": DEVICE, "id": VEHICLE_X}]}]));
        let query = union_query(vec![EntityConstraint {
            ids: vec![uri(VEHICLE_X)],
            ..typed("Vehicle")
        }]);
        let forwarded = narrow(ClientQuery::EntityQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// The union applies to a temporal query as it does to an entity query.
    #[tokio::test]
    async fn a_temporal_query_is_asked_only_for_the_selectors_a_block_covers() {
        let reg = registration(&json!([{"entities": [{"type": DEVICE}]}]));
        let query = TemporalQueryParameters {
            entity_selectors: vec![typed("Vehicle"), typed("Device")],
            ..TemporalQueryParameters::default()
        };
        let forwarded = narrow(ClientQuery::TemporalQuery(&query), &reg, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Device"));
    }

    /// Clause 5.7.4.4: a split temporal query keeps its temporal window, and a
    /// complete one carries the window, the instance limit and the aggregation
    /// members the local history is rendered with. A split query carrying `q`
    /// counts its `lastN` over the merged instances that meet `q`, so its
    /// sources are asked for every instance of the window, the window
    /// unchanged and no `lastN` or aggregation of their own.
    #[tokio::test]
    async fn a_temporal_query_keeps_its_window_under_split_and_everything_else_when_complete() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = temporal_query(
            "type=Vehicle&timerel=between&timeAt=2024-01-01T00:00:00Z&endTimeAt=2024-02-01T00:00:00Z&timeproperty=modifiedAt&lastN=2&q=speed%3E50&scopeQ=%2FMadrid&attrs=speed&options=aggregatedValues,sysAttrs&aggrMethods=avg,max&aggrPeriodDuration=PT1H&csf=tier%3D%3D%22gold%22",
        );
        let split = narrow_answering(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Split, TemporalAnswer::Instances).await;
        pretty_assertions::assert_eq!(split.len(), 1);
        let split = &split[0];
        let written = split.to_query_string();
        assert!(
            !written.contains("q=") && !written.contains("scopeQ") && !written.contains("attrs="),
            "{written}"
        );
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::Timerel), Some("between"));
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::TimeAt), Some("2024-01-01T00:00:00Z"));
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::EndTimeAt), Some("2024-02-01T00:00:00Z"));
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::Timeproperty), Some("modifiedAt"));
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::LastN), None);
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::Format), None);
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::AggrMethods), None);
        pretty_assertions::assert_eq!(split.value_of(ForwardedParameter::Csf), Some("tier==\"gold\""));

        let complete = narrow(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(complete.len(), 1);
        let complete = &complete[0];
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::Q), Some("speed>50"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::ScopeQ), Some("/Madrid"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::Attrs), Some("speed"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::Format), Some("aggregatedValues"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::Options), Some("sysAttrs"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::AggrMethods), Some("avg,max"));
        pretty_assertions::assert_eq!(complete.value_of(ForwardedParameter::AggrPeriodDuration), Some("PT1H"));
    }

    /// Clause 4.3.6.3: a per-block temporal query is narrowed the same way an
    /// entity query is (the block's id and attribute are named even though the
    /// client asked only for the type).
    #[tokio::test]
    async fn a_temporal_query_is_narrowed_per_block_like_an_entity_query() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let query = temporal_query("type=Vehicle&timerel=before&timeAt=2030-01-01T00:00:00Z");
        let forwarded = narrow(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Id), Some(VEHICLE_X));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Vehicle"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("speed"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Timerel), Some("before"));
    }

    /// Clause 4.5.23: a forwarded Linked Entity retrieval carries the traversal
    /// continuation, and the block declaring an attribute adds it even when the
    /// client named none.
    #[tokio::test]
    async fn a_retrieval_forwards_its_traversal_continuation_and_the_block_attribute() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let id = uri(VEHICLE_X);
        let params: GetEntityParams =
            serde_urlencoded::from_str("join=flat&joinLevel=2&containedBy=urn:ngsi-ld:Building:1,urn:ngsi-ld:Building:2&datasetId=urn:ngsi-ld:ds:1")
                .expect("valid retrieve parameters");
        let forwarded = narrow(ClientQuery::EntityRetrieve { id: &id, params: &params }, &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec![
                "attrs=speed&datasetId=urn%3Angsi-ld%3Ads%3A1&options=sysAttrs&join=flat&joinLevel=2&containedBy=urn%3Angsi-ld%3ABuilding%3A1%2Curn%3Angsi-ld%3ABuilding%3A2"
                    .to_string()
            ]
        );
    }

    /// Clause 5.7.2.4 refuses a `q` over Linked Entity Attributes without a
    /// retrieval as deep as its hops as a too deep query, so such a `q`
    /// travels with `join=inline`, in which the source nests its Linked
    /// Entities rather than appending them as matches, at the client's
    /// `joinLevel`. The client's `containedBy` stays behind, and so does its
    /// `join` beside a `q` crossing no Relationship, since this broker walks
    /// the Linked Entities of the merged answer itself (clause 4.5.23).
    #[tokio::test]
    async fn a_q_crossing_a_relationship_travels_with_an_inline_join_at_the_client_depth() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let hop = entity_query("type=Vehicle&q=isParkedIn%7Bcategory%7D%3D%3D%22commercial%22&join=flat&joinLevel=2&containedBy=urn:ngsi-ld:Building:1");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::EntityQuery(&hop), &block, SplitEntities::Complete).await),
            vec!["type=Vehicle&limit=1000&q=isParkedIn%7Bcategory%7D%3D%3D%22commercial%22&join=inline&joinLevel=2&options=sysAttrs".to_string()]
        );
        let default_depth = entity_query("type=Vehicle&q=isParkedIn%7Bcategory%7D%3D%3D%22commercial%22&join=inline&options=sysAttrs");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::EntityQuery(&default_depth), &block, SplitEntities::Complete).await),
            vec!["type=Vehicle&limit=1000&q=isParkedIn%7Bcategory%7D%3D%3D%22commercial%22&join=inline&options=sysAttrs".to_string()]
        );
        let no_hop = entity_query("type=Vehicle&q=speed%3E1&join=flat&joinLevel=2");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::EntityQuery(&no_hop), &block, SplitEntities::Complete).await),
            vec!["type=Vehicle&limit=1000&q=speed%3E1&options=sysAttrs".to_string()]
        );
    }

    /// Clause 4.5.23: the source walks the levels below the Linked Entity it is asked for,
    /// so the traversal that is left travels beside no `q`.
    #[tokio::test]
    async fn a_query_for_a_linked_entity_forwards_its_traversal_continuation() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = entity_query("id=urn:ngsi-ld:Vehicle:X&type=Vehicle&join=inline&joinLevel=2&containedBy=urn:ngsi-ld:Building:1");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::LinkedEntityQuery(&query), &block, SplitEntities::Complete).await),
            vec![
                "id=urn%3Angsi-ld%3AVehicle%3AX&type=Vehicle&limit=1000&options=sysAttrs&join=inline&joinLevel=2&containedBy=urn%3Angsi-ld%3ABuilding%3A1"
                    .to_string()
            ]
        );
        let alone = entity_query("id=urn:ngsi-ld:Vehicle:X&type=Vehicle");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::LinkedEntityQuery(&alone), &block, SplitEntities::Complete).await),
            vec!["id=urn%3Angsi-ld%3AVehicle%3AX&type=Vehicle&limit=1000&options=sysAttrs".to_string()]
        );
    }

    /// Clause 5.7.2.4: under split entities the `q` waits for the aggregation,
    /// and the retrieval it is read under stays behind with it.
    #[tokio::test]
    async fn a_split_query_holds_back_the_join_of_its_q() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let hop = entity_query("type=Vehicle&q=isParkedIn%7Bcategory%7D%3D%3D%22commercial%22&join=flat&joinLevel=2");
        pretty_assertions::assert_eq!(
            strings(&narrow(ClientQuery::EntityQuery(&hop), &block, SplitEntities::Split).await),
            vec!["type=Vehicle&limit=1000&options=sysAttrs".to_string()]
        );
    }

    /// Clause 4.5.23 under `temporal_linked_retrieval`: a client's own
    /// temporal query whose `q` follows no Relationship, or its retrieval, has
    /// its Linked Entities walked by this broker, so no source is sent `join`,
    /// `joinLevel` or `containedBy`; the continuation of a walk is, to the holder
    /// that serves it, and as a retrieval it still names no selection and no page.
    #[tokio::test]
    async fn only_a_temporal_retrieval_continuation_forwards_the_traversal() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let traversal = "timerel=after&timeAt=2020-01-01T00:00:00Z&join=inline&joinLevel=2&containedBy=urn:ngsi-ld:Building:1";
        let query = temporal_query(&format!("type=Vehicle&{traversal}"));
        let client = strings(&narrow(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Split).await);
        let [client] = client.as_slice() else {
            panic!("one block, one query: {client:?}");
        };
        for parameter in ["join=", "joinLevel=", "containedBy="] {
            assert!(!client.contains(parameter), "{parameter} travels: {client}");
        }

        let retrieval = temporal_query(traversal);
        let id = uri(VEHICLE_X);
        let walked_here = strings(
            &narrow(
                temporal_retrieve(&id, &retrieval, TemporalTraversal::WalkedHere),
                &block,
                SplitEntities::Complete,
            )
            .await,
        );
        pretty_assertions::assert_eq!(walked_here, vec!["timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&options=sysAttrs".to_string()]);

        let continuation = strings(
            &narrow(
                temporal_retrieve(&id, &retrieval, TemporalTraversal::Continued),
                &block,
                SplitEntities::Complete,
            )
            .await,
        );
        pretty_assertions::assert_eq!(
            continuation,
            vec!["timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&options=sysAttrs&join=inline&joinLevel=2&containedBy=urn%3Angsi-ld%3ABuilding%3A1".to_string()]
        );
    }

    /// Clause 5.7.4.4 under `temporal_linked_retrieval`: a temporal `q` crossing
    /// a Relationship travels with the join it is read under, as deep as the `q`
    /// and not as the client's join, whose Linked Entities this broker walks. A
    /// split query holds both back.
    #[tokio::test]
    async fn a_temporal_q_crossing_a_relationship_travels_with_a_join_as_deep_as_it_is() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let query = temporal_query("type=Vehicle&timerel=after&timeAt=2020-01-01T00:00:00Z&q=speed%3E5%7CisParkedIn%7Bcategory%7D&join=flat&joinLevel=4");
        let whole = narrow(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            whole
                .iter()
                .map(|query| (query.value_of(ForwardedParameter::Join), query.value_of(ForwardedParameter::JoinLevel)))
                .collect::<Vec<_>>(),
            vec![(Some("inline"), Some("1"))]
        );
        let split = narrow(ClientQuery::TemporalQuery(&query), &block, SplitEntities::Split).await;
        assert!(split.iter().all(|query| query.value_of(ForwardedParameter::Join).is_none()), "{split:?}");
    }

    /// Clause 4.3.6.1: a source is asked for the names its registration declares
    /// alone, and an answer to those holds no Scope. So the Scope is asked of a
    /// block that declares whole entities, and by a query of one that names it.
    #[tokio::test]
    async fn the_scope_is_asked_of_the_blocks_that_offer_it() {
        let scope = "https://uri.etsi.org/ngsi-ld/scope";
        let blocks = registration(&json!([
            {"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]},
            {"entities": [{"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:.*"}]},
            {"entities": [{"type": VEHICLE}], "relationshipNames": [FUEL], "propertyNames": [scope]}
        ]));
        let id = uri(VEHICLE_X);
        let params = temporal_query("type=Vehicle&timerel=after&timeAt=2024-01-01T00:00:00Z&lastN=1");
        let window = "timerel=after&timeAt=2024-01-01T00%3A00%3A00Z&lastN=1&options=sysAttrs";
        let scope = |client| narrow_answering(client, &blocks, SplitEntities::Complete, TemporalAnswer::Scope);
        pretty_assertions::assert_eq!(
            strings(&scope(ClientQuery::TemporalQuery(&params)).await),
            [
                format!("type=Vehicle&idPattern=urn%3Angsi-ld%3AVehicle%3A.*&limit=1000&{window}"),
                format!("type=Vehicle&limit=1000&attrs=scope%2Cfuel&{window}"),
            ]
        );
        let retrieved = strings(&scope(temporal_retrieve(&id, &params, TemporalTraversal::WalkedHere)).await);
        pretty_assertions::assert_eq!(retrieved, [window]);
    }

    /// Table 6.19.3.1-1: the entity is named by the path and one history is no
    /// collection clause 4.12 pages, so a block registering a type and a
    /// pattern adds neither to the forwarded retrieval, nor a page size.
    #[tokio::test]
    async fn a_temporal_retrieval_forwards_no_selection_and_no_page() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE, "idPattern": "urn:ngsi-ld:Vehicle:.*"}]}]));
        let id = uri(VEHICLE_X);
        let params = temporal_query("timerel=before&timeAt=2030-01-01T00:00:00Z");
        let forwarded = narrow(temporal_retrieve(&id, &params, TemporalTraversal::WalkedHere), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec!["timerel=before&timeAt=2030-01-01T00%3A00%3A00Z&options=sysAttrs".to_string()]
        );
    }

    /// Clause 4.3.6.1: the block's attribute constraint narrows the client's
    /// `attrs`, and the dataset and window members Table 6.19.3.1-1 defines
    /// travel unchanged.
    #[tokio::test]
    async fn a_temporal_retrieval_forwards_the_block_attribute_dataset_and_window() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let id = uri(VEHICLE_X);
        let params = temporal_query("attrs=speed,fuel&datasetId=urn:ngsi-ld:ds:1&timerel=after&timeAt=2024-01-01T00:00:00Z&lastN=2&options=sysAttrs");
        let forwarded = narrow(temporal_retrieve(&id, &params, TemporalTraversal::WalkedHere), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(
            strings(&forwarded),
            vec!["attrs=speed&datasetId=urn%3Angsi-ld%3Ads%3A1&timerel=after&timeAt=2024-01-01T00%3A00%3A00Z&lastN=2&options=sysAttrs".to_string()]
        );
    }

    /// A temporal retrieval whose target the block does not cover produces no
    /// forwarded retrieval for that block.
    #[tokio::test]
    async fn a_temporal_retrieval_skips_a_block_that_does_not_cover_the_entity() {
        let block = registration(&json!([{"entities": [{"id": "urn:ngsi-ld:Vehicle:Other", "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let id = uri(VEHICLE_X);
        let params = temporal_query("timerel=before&timeAt=2030-01-01T00:00:00Z");
        let forwarded = narrow(temporal_retrieve(&id, &params, TemporalTraversal::WalkedHere), &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// Clause 6.3.20: the temporal query model the retrieval is read into can
    /// hold members Table 6.19.3.1-1 does not define, and none of them is ever
    /// written into the forwarded retrieval.
    #[tokio::test]
    async fn a_temporal_retrieval_never_writes_a_query_only_parameter() {
        let block = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let id = uri(VEHICLE_X);
        let params = temporal_query(
            "type=Vehicle&id=urn:ngsi-ld:Vehicle:X&idPattern=urn:ngsi-ld:Vehicle:.*&q=speed%3E1&scopeQ=%2FMadrid&csf=tier%3D%3D1&limit=3&timerel=after&timeAt=2024-01-01T00:00:00Z",
        );
        let forwarded = strings(&narrow(temporal_retrieve(&id, &params, TemporalTraversal::WalkedHere), &block, SplitEntities::Complete).await);
        pretty_assertions::assert_eq!(forwarded, vec!["timerel=after&timeAt=2024-01-01T00%3A00%3A00Z&options=sysAttrs".to_string()]);
    }

    /// The forwarded retrieval is admitted by the receiving binding, whatever
    /// representation, projection or continuation the client asked for.
    #[tokio::test]
    async fn a_forwarded_temporal_retrieval_is_admitted_by_the_retrieval_binding() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let id = uri(VEHICLE_X);
        for (raw, traversal) in [
            (
                "attrs=speed&datasetId=@none&lang=en&timerel=after&timeAt=2024-01-01T00:00:00Z&lastN=2&options=sysAttrs",
                TemporalTraversal::WalkedHere,
            ),
            (
                "timerel=between&timeAt=2024-01-01T00:00:00Z&endTimeAt=2024-02-01T00:00:00Z&timeproperty=modifiedAt&format=aggregatedValues&aggrMethods=avg,max&aggrPeriodDuration=PT1H",
                TemporalTraversal::WalkedHere,
            ),
            (
                "timerel=after&timeAt=2024-01-01T00:00:00Z&join=flat&joinLevel=2&containedBy=urn:ngsi-ld:Building:1",
                TemporalTraversal::Continued,
            ),
        ] {
            let params = temporal_query(raw);
            let forwarded = strings(&narrow(temporal_retrieve(&id, &params, traversal), &block, SplitEntities::Complete).await);
            let [forwarded] = forwarded.as_slice() else {
                panic!("one block, one retrieval: {forwarded:?}");
            };
            serde_urlencoded::from_str::<TemporalRetrieveParameters>(forwarded).unwrap_or_else(|error| panic!("{forwarded}: {error}"));
        }
    }

    /// A retrieval whose target the block does not cover produces no forwarded
    /// query for that block.
    #[tokio::test]
    async fn a_retrieval_skips_a_block_that_does_not_cover_the_entity() {
        let block = registration(&json!([{"entities": [{"id": "urn:ngsi-ld:Vehicle:Other", "type": VEHICLE}], "propertyNames": [SPEED]}]));
        let id = uri(VEHICLE_X);
        let params = GetEntityParams::default();
        let forwarded = narrow(ClientQuery::EntityRetrieve { id: &id, params: &params }, &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// Clauses 5.7.1.3 and 5.7.1.4: a retrieval naming a type reaches a block
    /// only when the block covers the entity under one of the selected types,
    /// and the source is told the type so it applies the same selection.
    #[tokio::test]
    async fn a_typed_retrieval_forwards_the_type_the_block_covers() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}]}]));
        let id = uri(VEHICLE_X);
        let params: GetEntityParams = serde_urlencoded::from_str("type=Vehicle").expect("valid retrieve parameters");
        let forwarded = narrow(ClientQuery::EntityRetrieve { id: &id, params: &params }, &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), vec!["type=Vehicle&options=sysAttrs".to_string()]);
    }

    /// Clause 5.7.1.4: a block registering the entity under a type outside the
    /// selector does not hold the target, so it forwards nothing.
    #[tokio::test]
    async fn a_typed_retrieval_skips_a_block_registering_another_type() {
        let block = registration(&json!([{"entities": [{"id": VEHICLE_X, "type": "https://example.org/Car"}]}]));
        let id = uri(VEHICLE_X);
        let params: GetEntityParams = serde_urlencoded::from_str("type=Vehicle").expect("valid retrieve parameters");
        let forwarded = narrow(ClientQuery::EntityRetrieve { id: &id, params: &params }, &block, SplitEntities::Complete).await;
        pretty_assertions::assert_eq!(strings(&forwarded), Vec::<String>::new());
    }

    /// The wildcard and a conjunction cannot be narrowed member by member, so
    /// they are forwarded whole to a block registering one of the types; an
    /// alternation is narrowed per block, so each
    /// covering block forwards its own covered name.
    #[tokio::test]
    async fn only_a_flat_alternation_of_types_is_narrowed_per_block() {
        let both = registration(&json!([{"entities": [{"type": VEHICLE}]}, {"entities": [{"type": DEVICE}]}]));
        let conjunction = entity_query("type=%28Vehicle%3BDevice%29");
        let forwarded = narrow(ClientQuery::EntityQuery(&conjunction), &both, SplitEntities::Complete).await;
        // Both blocks forward the conjunction whole, so the two queries are
        // identical and collapse to one.
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("(Vehicle;Device)"));

        // The alternation names Car by its aliased IRI, so the request context
        // spells it under that alias for the leaf to compact back to `Car`.
        let reg = registration(&json!([{"entities": [{"type": VEHICLE}]}, {"entities": [{"type": "https://example.org/Car"}]}]));
        let alternation = entity_query("type=Vehicle,Car,Device");
        let forwarded = narrow_aliased(
            ClientQuery::EntityQuery(&alternation),
            &reg,
            SplitEntities::Complete,
            JsonLiteral::admit(r#"{"Car": "https://example.org/Car"}"#).expect("an admissible literal"),
        )
        .await;
        let types = forwarded
            .iter()
            .filter_map(|query| query.value_of(ForwardedParameter::Type))
            .collect::<Vec<_>>();
        pretty_assertions::assert_eq!(types, vec!["Vehicle", "Car"]);
    }

    /// A client attribute is kept in its own spelling when its expanded IRI matches a declared attribute IRI: under an aliased `@context` the forwarded term is the alias `spd`, not the IRI's last segment `speed`.
    #[tokio::test]
    async fn an_aliased_client_attribute_is_forwarded_under_its_alias_not_the_iri_segment() {
        let block = registration(&json!([{"entities": [{"type": ALIASED_VEHICLE}], "propertyNames": [ALIASED_SPEED]}]));
        let query = entity_query("type=Veh&attrs=spd");
        let forwarded = narrow_aliased(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete, aliased_context()).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Veh"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("spd"));
        assert!(
            !forwarded[0].to_query_string().contains("speed"),
            "the IRI's last segment must not leak: {}",
            forwarded[0].to_query_string()
        );
    }

    /// A client asking only for the type has the exclusive block's declared attribute added, compacted through the request context to the alias `spd` rather than the last segment `speed`.
    #[tokio::test]
    async fn an_aliased_block_attribute_is_supplied_under_its_alias_not_the_iri_segment() {
        let block = registration(&json!([{"entities": [{"type": ALIASED_VEHICLE}], "propertyNames": [ALIASED_SPEED]}]));
        let query = entity_query("type=Veh");
        let forwarded = narrow_aliased(ClientQuery::EntityQuery(&query), &block, SplitEntities::Complete, aliased_context()).await;
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Veh"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("spd"));
        assert!(
            !forwarded[0].to_query_string().contains("speed"),
            "the IRI's last segment must not leak: {}",
            forwarded[0].to_query_string()
        );
    }

    /// Clause 4.3.6.6: a registration configuring its own `jsonldContext` is
    /// sent every name in that context (the client's type, attributes, query
    /// and filter terms reworded, and the block's supplied names compacted
    /// against it), never in the client's spelling.
    #[tokio::test]
    async fn a_configured_context_rewords_every_forwarded_name() {
        let engine = offline_engine();
        let inbound = ContextSpec::from_body(aliased_context());
        let forwarding = ContextSpec::from_body(
            JsonLiteral::admit(&json!({ "velocity": ALIASED_SPEED, "Car": ALIASED_VEHICLE }).to_string()).expect("an admissible literal"),
        );
        let resolver = TermResolver::new(&engine, &inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, &forwarding, Rewording::Reword)
            .await
            .expect("the forwarding context processes");

        let block = registration(&json!([{"entities": [{"type": ALIASED_VEHICLE}], "propertyNames": [ALIASED_SPEED]}]));
        let query = entity_query("type=Veh&attrs=spd&q=spd%3E1&jsonKeys=spd&csf=spd%3D%3D1");
        let forwarded = ForwardedQuery::for_registration(
            ClientQuery::EntityQuery(&query),
            &block,
            SplitEntities::Complete,
            None,
            TemporalAnswer::AsRequested,
            &names,
        )
        .await
        .expect("narrowing succeeds")
        .into_queries()
        .collect::<Vec<_>>();
        pretty_assertions::assert_eq!(forwarded.len(), 1);
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Type), Some("Car"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Attrs), Some("velocity"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Q), Some("velocity>1"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::JsonKeys), Some("velocity"));
        pretty_assertions::assert_eq!(forwarded[0].value_of(ForwardedParameter::Csf), Some("velocity==1"));

        let supplied = ForwardedQuery::for_registration(
            ClientQuery::EntityQuery(&entity_query("")),
            &block,
            SplitEntities::Complete,
            None,
            TemporalAnswer::AsRequested,
            &names,
        )
        .await
        .expect("narrowing succeeds")
        .into_queries()
        .collect::<Vec<_>>();
        pretty_assertions::assert_eq!(supplied[0].value_of(ForwardedParameter::Type), Some("Car"));
        pretty_assertions::assert_eq!(supplied[0].value_of(ForwardedParameter::Attrs), Some("velocity"));
    }

    /// Clause 4.3.6.6: what a purge deletes is spelled in the registration's own
    /// context like every other name, at a block that declares Attributes and at one
    /// that declares none.
    #[tokio::test]
    async fn a_configured_context_rewords_what_a_purge_deletes() {
        let engine = offline_engine();
        let inbound = ContextSpec::from_body(aliased_context());
        let forwarding = ContextSpec::from_body(
            JsonLiteral::admit(&json!({ "velocity": ALIASED_SPEED, "Car": ALIASED_VEHICLE }).to_string()).expect("an admissible literal"),
        );
        let resolver = TermResolver::new(&engine, &inbound);
        let names = ForwardedNames::prepare(&engine, &resolver, &forwarding, Rewording::Reword)
            .await
            .expect("the forwarding context processes");
        let declaring = registration(&json!([{"entities": [{"type": ALIASED_VEHICLE}], "propertyNames": [ALIASED_SPEED]}]));
        let whole = registration(&json!([{"entities": [{"type": ALIASED_VEHICLE}]}]));
        let query = entity_query("type=Veh");
        let listed = |name: &str| vec![name.parse().expect("a valid name")];
        let dataset = DatasetPurgeScope::Unfiltered;
        let (drop, keep, keep_other) = (
            PurgeMode::Drop {
                attributes: listed("spd"),
                dataset: dataset.clone(),
            },
            PurgeMode::Keep {
                attributes: listed("spd"),
                dataset: dataset.clone(),
            },
            PurgeMode::Keep {
                attributes: listed("https://example.org/owner"),
                dataset,
            },
        );
        for (registration, mode, expected) in [
            (&declaring, &drop, vec!["type=Car&drop=velocity"]),
            (&declaring, &keep, vec![]),
            (&declaring, &keep_other, vec!["type=Car&drop=velocity"]),
            (&whole, &drop, vec!["type=Car&drop=velocity"]),
            (&whole, &keep, vec!["type=Car&keep=velocity"]),
        ] {
            let purge = ClientPurge::of(mode, &query, &resolver).await.expect("the names expand");
            let selections = PurgeSelection::of_registration(ClientQuery::EntityQuery(&query), &purge, registration, &names)
                .await
                .expect("narrowing succeeds");
            let written: Vec<String> = selections.iter().map(PurgeSelection::to_query_string).collect();
            pretty_assertions::assert_eq!(written, expected, "{mode:?}");
        }
    }

    /// A registration of Vehicles in the blocks `information` listing the
    /// `datasetId`s `dataset_ids` (Table 5.2.9-1).
    fn registration_listing(information: &Value, dataset_ids: &[&str]) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": information,
            "datasetId": dataset_ids,
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// The `datasetId` each query forwarded for `client` names, one entry per
    /// forwarded query.
    async fn forwarded_dataset_ids(client: ClientQuery<'_>, registration: &ContextSourceRegistration) -> Vec<Option<String>> {
        narrow(client, registration, SplitEntities::Complete)
            .await
            .iter()
            .map(|query| query.value_of(ForwardedParameter::DatasetId).map(ToOwned::to_owned))
            .collect()
    }

    /// Clause 4.3.6.1 and Table 5.2.9-1: a query is forwarded naming only the
    /// `datasetId`s the registration lists, in the order the client wrote
    /// them, and naming every listed one when the client names none.
    #[tokio::test]
    async fn a_query_asks_a_source_only_for_the_dataset_ids_its_registration_lists() {
        let vehicles = json!([{"entities": [{"type": VEHICLE}]}]);
        let listing_a = registration_listing(&vehicles, &["urn:ngsi-ld:Dataset:a"]);
        let listing_default_and_a = registration_listing(&vehicles, &["@none", "urn:ngsi-ld:Dataset:a"]);
        for (query, registration, forwarded) in [
            (
                "type=Vehicle&datasetId=urn:ngsi-ld:Dataset:a,urn:ngsi-ld:Dataset:b",
                &listing_a,
                "urn:ngsi-ld:Dataset:a",
            ),
            ("type=Vehicle", &listing_a, "urn:ngsi-ld:Dataset:a"),
            ("type=Vehicle", &listing_default_and_a, "@none,urn:ngsi-ld:Dataset:a"),
            ("type=Vehicle&datasetId=@none,urn:ngsi-ld:Dataset:b", &listing_default_and_a, "@none"),
            (
                "type=Vehicle&datasetId=urn:ngsi-ld:Dataset:a,@none",
                &listing_default_and_a,
                "urn:ngsi-ld:Dataset:a,@none",
            ),
        ] {
            let params = entity_query(query);
            pretty_assertions::assert_eq!(
                forwarded_dataset_ids(ClientQuery::EntityQuery(&params), registration).await,
                vec![Some(forwarded.to_owned())],
                "{query}"
            );
        }
    }

    /// Clause 5.12: a registration listing none of the client's `datasetId`s
    /// has nothing to answer, so no query is forwarded to it.
    #[tokio::test]
    async fn a_query_naming_only_unlisted_dataset_ids_is_forwarded_nowhere() {
        let listing_a = registration_listing(&json!([{"entities": [{"type": VEHICLE}]}]), &["urn:ngsi-ld:Dataset:a"]);
        let params = entity_query("type=Vehicle&datasetId=urn:ngsi-ld:Dataset:b,@none");
        pretty_assertions::assert_eq!(narrow(ClientQuery::EntityQuery(&params), &listing_a, SplitEntities::Complete).await, Vec::new());
    }

    /// Table 5.2.9-1: a registration listing no `datasetId` restricts none, so
    /// it is sent the client's `datasetId` as written, and none when the
    /// client names none.
    #[tokio::test]
    async fn a_registration_listing_no_dataset_id_is_sent_the_client_dataset_ids_as_written() {
        let unlisted = registration(&json!([{"entities": [{"type": VEHICLE}]}]));
        let named = entity_query("type=Vehicle&datasetId=urn:ngsi-ld:Dataset:b,@none");
        pretty_assertions::assert_eq!(
            forwarded_dataset_ids(ClientQuery::EntityQuery(&named), &unlisted).await,
            vec![Some("urn:ngsi-ld:Dataset:b,@none".to_owned())]
        );
        let unnamed = entity_query("type=Vehicle");
        pretty_assertions::assert_eq!(forwarded_dataset_ids(ClientQuery::EntityQuery(&unnamed), &unlisted).await, vec![None]);
    }

    /// Clauses 4.3.6.1 and 4.3.6.3: the `datasetId` is a member of the
    /// registration, so every block it forwards a query for names the same
    /// ones.
    #[tokio::test]
    async fn every_block_of_a_registration_names_the_same_dataset_ids() {
        let two_blocks = registration_listing(
            &json!([
                {"entities": [{"type": VEHICLE}], "propertyNames": [SPEED]},
                {"entities": [{"type": VEHICLE}], "propertyNames": [FUEL]}
            ]),
            &["urn:ngsi-ld:Dataset:a"],
        );
        let params = entity_query("type=Vehicle&datasetId=urn:ngsi-ld:Dataset:a,urn:ngsi-ld:Dataset:b");
        pretty_assertions::assert_eq!(
            forwarded_dataset_ids(ClientQuery::EntityQuery(&params), &two_blocks).await,
            vec![Some("urn:ngsi-ld:Dataset:a".to_owned()), Some("urn:ngsi-ld:Dataset:a".to_owned())]
        );
    }

    /// Clause 4.3.6.1: Retrieve Entity, Query Temporal Evolution of Entities
    /// and Retrieve Temporal Evolution of an Entity ask a source for the
    /// `datasetId`s its registration lists as Query Entities does.
    #[tokio::test]
    async fn every_forwarded_read_asks_a_source_only_for_the_dataset_ids_its_registration_lists() {
        let listing_a = registration_listing(&json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}]}]), &["urn:ngsi-ld:Dataset:a"]);
        let id = uri(VEHICLE_X);
        for (written, forwarded) in [
            ("&datasetId=urn:ngsi-ld:Dataset:b,urn:ngsi-ld:Dataset:a", "urn:ngsi-ld:Dataset:a"),
            ("", "urn:ngsi-ld:Dataset:a"),
        ] {
            let retrieve: GetEntityParams = serde_urlencoded::from_str(written.trim_start_matches('&')).expect("valid retrieve parameters");
            let temporal = temporal_query(&format!("type=Vehicle&timerel=after&timeAt=2024-01-01T00:00:00Z{written}"));
            let history = temporal_query(&format!("timerel=after&timeAt=2024-01-01T00:00:00Z{written}"));
            for client in [
                ClientQuery::EntityRetrieve { id: &id, params: &retrieve },
                ClientQuery::TemporalQuery(&temporal),
                temporal_retrieve(&id, &history, TemporalTraversal::WalkedHere),
            ] {
                pretty_assertions::assert_eq!(
                    forwarded_dataset_ids(client, &listing_a).await,
                    vec![Some(forwarded.to_owned())],
                    "{client:?} with {written:?}"
                );
            }
        }
    }

    /// Clauses 5.7.2.4 and 5.7.4.4: the filters and the Attribute list of a
    /// split query read every instance of the merged entity, and the
    /// `datasetId`s are kept only then, so a source is asked for all it may
    /// provide, and one whose registration lists other `datasetId`s is asked
    /// too. Without either the source keeps the named ones itself, and a
    /// registration listing others does not match (clause 5.12). A retrieval has
    /// no filter, so it names them whatever the deployment's `splitEntities` is.
    #[tokio::test]
    async fn a_split_query_that_reads_every_dataset_asks_a_source_for_the_instances_of_every_one() {
        let vehicles = json!([{"entities": [{"id": VEHICLE_X, "type": VEHICLE}]}]);
        let unlisted = registration(&vehicles);
        let listing_a = registration_listing(&vehicles, &["urn:ngsi-ld:Dataset:a"]);
        let id = uri(VEHICLE_X);
        let selecting = "type=Vehicle&datasetId=urn:ngsi-ld:Dataset:b";
        let window = "timerel=after&timeAt=2024-01-01T00:00:00Z";
        let asked = async |client: ClientQuery<'_>, source: &ContextSourceRegistration| -> Vec<Option<String>> {
            narrow(client, source, SplitEntities::Split)
                .await
                .iter()
                .map(|query| query.value_of(ForwardedParameter::DatasetId).map(ToOwned::to_owned))
                .collect()
        };
        let (named_a, named_b) = (Some("urn:ngsi-ld:Dataset:a".to_owned()), Some("urn:ngsi-ld:Dataset:b".to_owned()));
        for (filter, of_unlisted, of_listing_a) in [
            ("&q=speed>50", vec![None], vec![named_a.clone()]),
            ("&attrs=speed", vec![None], vec![named_a]),
            ("", vec![named_b.clone()], vec![]),
            ("&pick=speed", vec![named_b], vec![]),
        ] {
            let entities = entity_query(&format!("{selecting}{filter}"));
            let temporal = temporal_query(&format!("{selecting}{filter}&{window}"));
            for client in [ClientQuery::EntityQuery(&entities), ClientQuery::TemporalQuery(&temporal)] {
                pretty_assertions::assert_eq!(asked(client, &unlisted).await, of_unlisted, "{filter}: {client:?}");
                pretty_assertions::assert_eq!(asked(client, &listing_a).await, of_listing_a, "{filter}: {client:?}");
            }
        }
        let temporal = temporal_query(&format!("{selecting}&q=speed>50&{window}"));
        let retrieval = temporal_retrieve(&id, &temporal, TemporalTraversal::WalkedHere);
        pretty_assertions::assert_eq!(
            narrow(retrieval, &unlisted, SplitEntities::Split)
                .await
                .iter()
                .map(|query| query.value_of(ForwardedParameter::DatasetId))
                .collect::<Vec<_>>(),
            vec![Some("urn:ngsi-ld:Dataset:b")]
        );
    }
}
