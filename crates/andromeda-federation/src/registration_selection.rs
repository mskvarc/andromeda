//! Which registrations a forwarded operation contacts (clauses 4.3.6, 5.5.14
//! and 5.12).
//!
//! Every operation that forwards a selection of entities (the reads, `EntityMap`
//! creation and Purge Entities) selects its registrations the same way: the
//! ones a live `EntityMap` names or the ones clause 5.12 matches, held to what
//! they serve, to the forwarding phase's modes, and to the filters the request
//! places on registrations.

use crate::{
    FederationService,
    entity_read::mode_admitted,
    error::FederationError,
    expanded_constraints::ExpandedConstraints,
    forwarded_query::client_query::ClientQuery,
    linked_entity_read::LinkedEntityBinding,
    operation::ForwardingOperation,
    read_binding::{ReadIntent, read_binding_for},
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest},
    source_reach::SourceReach,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::{
    entity_map::EntityMap,
    registration::{
        ContextSourceRegistration,
        selection::{RegistrationFilters, ScopeFilter, TemporalPartition},
    },
};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    entity_constraint::EntityConstraint,
    filter::reading::filter_reading::FilterReading,
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::Written,
    scope::scope_query::ScopeQuery,
};
use andromeda_registration::store::preselect::RegistrationPreselect;
use chrono::Utc;
use tracing::warn;

/// What a forwarded operation selects its registrations by.
pub(crate) struct RegistrationSelection<'a> {
    /// The union of entity selectors the operation asks for (clause 5.2.33): a
    /// registration is contacted when some selector matches it (clause 5.12), each
    /// by its own type selector, identifiers and identifier pattern.
    pub(crate) selectors: &'a [EntityConstraint<Written>],
    /// Which of the matching registrations are contacted.
    pub(crate) reach: SourceReach<'a>,
    /// The reading of the expanded context source filter, evaluated against
    /// each registration's Context Source Properties (clause 4.9).
    pub(crate) csf: Option<&'a FilterReading>,
    /// The Scope query a registration's declared `scope` has to match for it
    /// to be contacted, absent for a read whose entities may be split. A
    /// registration declaring no `scope` is contacted, the query travelling with
    /// the request (clauses 4.3.6.7 and 5.12, Table 5.2.9-1).
    pub(crate) scope_q: Option<&'a ScopeQuery>,
    /// The client's geoquery, compiled: a registration whose declared geometry
    /// cannot hold a matching Entity is not contacted (clauses 4.3.6.1 and
    /// 5.10.2.4).
    pub(crate) geo: Option<&'a CompiledGeoQuery>,
    /// The `datasetId`s the sources are asked for, absent for a query whose
    /// filters are applied to split entities: a registration declaring
    /// `datasetId`s is contacted only when it shares one (clause 5.12).
    pub(crate) dataset: Option<&'a [DatasetSelector]>,
    /// What the registration must be able to serve (clause 4.20).
    pub(crate) serving: RegistrationServing,
    /// The modes this forwarding phase admits (clause 4.3.6.2).
    pub(crate) mode_filter: CsrModeFilter,
    /// The `EntityMap` the operation runs under (clause 5.5.14).
    pub(crate) entity_map: EntityMapInUse<'a>,
}

/// What a registration must be able to serve to be selected.
///
/// A retrieval (clauses 5.7.1.4, 5.7.3.4), a temporal query and an `EntityMap`
/// creation (clauses 5.14.4.4, 5.14.5.4) are each bound to one fixed
/// operation. An entity query (clause 5.7.2) is bound per registration to
/// whichever of its two bindings the registration advertises (clauses 4.3.6.1,
/// 6.23.1), so it admits any registration that has a binding for the client's
/// query. A purge answers for a matching registration that cannot serve it
/// (clause 5.6.21.4), so it selects every one.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RegistrationServing {
    /// The registration must advertise this exact operation, or an operation
    /// group containing it (Table 4.20-2).
    Operation(ForwardingOperation),
    /// The registration must advertise one of the two Query Entities bindings
    /// (clause 6.23.1, Table 4.20-1).
    EntityQuery(ReadIntent),
    /// The registration must advertise an operation a Linked Entity is read by
    /// (clause 4.5.23): a query or the retrieval of an Entity.
    LinkedEntity,
    /// Every matching registration, whatever it advertises: the caller decides
    /// what one that cannot serve the operation means.
    Unchecked,
}

impl RegistrationServing {
    /// Whether `csr` is selected by what it serves.
    fn admits(self, csr: &ContextSourceRegistration) -> bool {
        match self {
            RegistrationServing::Operation(operation) => operation.matches(csr),
            RegistrationServing::EntityQuery(intent) => read_binding_for(intent, csr).is_some(),
            RegistrationServing::LinkedEntity => LinkedEntityBinding::of(csr).is_some(),
            RegistrationServing::Unchecked => true,
        }
    }
}

impl FederationService {
    /// Whether the tenant holds a registration, so a context source may hold
    /// what this broker does not. The count is kept in memory, so asking reads
    /// nothing.
    #[must_use]
    pub fn holds_registrations(&self) -> bool {
        !self.census.holds_none()
    }

    /// The registrations a forwarded operation contacts: those a live
    /// `EntityMap` names, or those clause 5.12 matches, narrowed to the ones
    /// serving the operation, admitted by the phase's mode filter and passing
    /// the request's registration filters.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Query`] when a selector's type cannot be
    /// expanded against `context`, and [`FederationError::Registration`] when
    /// the registrations cannot be read.
    pub(crate) async fn select_registrations(
        &self,
        context: &ContextSpec,
        selection: RegistrationSelection<'_>,
    ) -> Result<Vec<ContextSourceRegistration>, FederationError> {
        let mode_filter = selection.mode_filter;
        let mut registrations = self.matching_registrations(context, selection).await?;
        registrations.retain(|registration| mode_admitted(registration, mode_filter));
        Ok(registrations)
    }

    /// The registrations that match the one Entity `request` names, in the modes it
    /// contacts, and serve it as `serving` says. A request that cannot be forwarded,
    /// because the target admits no federation or the request already looped back onto
    /// this broker, matches none and reads nothing.
    ///
    /// # Errors
    ///
    /// As [`FederationService::select_registrations`].
    pub(crate) async fn registrations_naming(
        &self,
        target: &ContextTarget,
        request: &ForwardRetrieveRequest<'_>,
        serving: RegistrationServing,
    ) -> Result<Vec<ContextSourceRegistration>, FederationError> {
        if !target.permits_federation() || self.is_loop_detected(request.triggering.via) {
            return Ok(Vec::new());
        }
        self.select_registrations(
            request.context,
            RegistrationSelection {
                selectors: &request.client_query.selectors(),
                reach: request.reach,
                csf: None,
                scope_q: None,
                geo: None,
                dataset: request.client_query.dataset_ids(),
                serving,
                mode_filter: request.mode_filter,
                entity_map: request.entity_map,
            },
        )
        .await
    }

    /// The registrations a forwarded operation matches whatever their mode:
    /// the mode of each is left for the phase that contacts it to decide, so a
    /// request with several phases reads them once (clause 4.3.6.2).
    ///
    /// # Errors
    ///
    /// As [`FederationService::select_registrations`].
    pub(crate) async fn matching_registrations(
        &self,
        context: &ContextSpec,
        selection: RegistrationSelection<'_>,
    ) -> Result<Vec<ContextSourceRegistration>, FederationError> {
        // A tenant holding no registration has none for the operation to
        // reach, so no registration is read.
        if self.census.holds_none() {
            return Ok(Vec::new());
        }
        // Registrations store expanded type IRIs, so each selector's compact
        // type is expanded before matching.
        let registrations = if let Some(map) = selection.entity_map.referenced() {
            self.registrations_of_map(map).await?
        } else {
            let prepared = self.engine.prepare_term_context(context);
            let expanded = ExpandedConstraints::expand(&self.engine, &prepared, selection.selectors).await?;
            // The store narrows by the geoquery's box alone, so the typed
            // judgement below stays the authority on the geometry too.
            let preselect = RegistrationPreselect {
                entities: &expanded.specifications(),
                geo: selection.geo,
            };
            self.routing.find_matching(&preselect).await?
        };
        // A forwarded operation matches by clause 5.12, which has no temporal
        // axis.
        let filters = RegistrationFilters {
            scope: selection.scope_q.map_or(ScopeFilter::Unfiltered, ScopeFilter::PossibleScope),
            geo: selection.geo,
            csf: selection.csf,
            dataset: selection.dataset,
            temporal: TemporalPartition::NotApplied,
        };
        Ok(registrations
            .into_iter()
            .filter(|registration| {
                selection.serving.admits(registration)
                    && selection.reach.admits(&registration.id)
                    && filters.admits(registration).unwrap_or_else(|error| {
                        warn!(registration = %registration.id, %error, "the Context Source Properties of a stored registration could not be read for the context source filter");
                        false
                    })
            })
            .collect())
    }

    /// The Scope query `client_query` selects its registrations by, under the
    /// `splitEntities` it resolves to: none for a split read (clauses 5.7.2.4
    /// and 5.7.4.4).
    pub(crate) const fn registration_scope_query<'q>(&self, client_query: &'q ClientQuery<'_>) -> Option<&'q ScopeQuery> {
        self.split_entities(client_query.split_entities())
            .registration_scope_query(client_query.scope_q())
    }

    /// The registrations a request that references a live `EntityMap` contacts:
    /// the map's sources, looked up by identifier, in place of clause 5.12
    /// matching (clause 5.5.14, clause 5.12 last paragraph).
    async fn registrations_of_map(&self, map: &EntityMap) -> Result<Vec<ContextSourceRegistration>, FederationError> {
        let mut registrations = Vec::new();
        for registration_id in map.registrations() {
            if let Some(registration) = self.directory.get(registration_id).await?
                && registration.lifecycle.in_force_at(Utc::now())
            {
                registrations.push(registration);
            }
        }
        Ok(registrations)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        fixed_registration_store::{FixedRegistrationStore, offline_service, offline_service_over},
        operation::ForwardingOperation,
        read_binding::ReadIntent,
        registration_selection::{RegistrationSelection, RegistrationServing},
        request::{CsrModeFilter, EntityMapInUse},
        source_reach::SourceReach,
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
    use andromeda_ngsi_ld_lexicon::time::rendering::instant_text;
    use andromeda_ngsi_ld_model::{entity_map::EntityMap, registration::ContextSourceRegistration};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        filter::{
            Filter,
            expansion::expand_filter,
            json_key_attributes::JsonKeyAttributes,
            language_matching::LanguageMatching,
            reading::filter_reading::FilterReading,
        },
        geo::compiled_geo_query::CompiledGeoQuery,
        name_stage::Written,
        scope::scope_query::ScopeQuery,
    };
    use chrono::{Duration, Utc};
    use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, json};
    use std::sync::Arc;

    fn registration(operations: Option<&[&str]>) -> ContextSourceRegistration {
        let mut document = json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let Some(operations) = operations {
            document["operations"] = json!(operations);
        }
        sonic_rs::from_value(&document).expect("valid registration")
    }

    /// Clause 5.7.1.4: a retrieval is forwarded only to registrations that
    /// "match and support the retrieveEntity operation" (`retrieveEntity`
    /// itself, a Table 4.20-2 group containing it, or no `operations` at all,
    /// which clause 5.2.9 makes `federationOps`). One advertising only a query
    /// operation is never contacted for it, while an entity query still
    /// reaches it (clause 6.23.1).
    #[test]
    fn a_retrieval_admits_only_registrations_supporting_retrieve_entity() {
        let retrieval = RegistrationServing::Operation(ForwardingOperation::RetrieveEntity);
        for supporting in [
            &["retrieveEntity"][..],
            &["federationOps"],
            &["associationOps"],
            &["retrieveOps"],
            &["redirectionOps"],
        ] {
            assert!(retrieval.admits(&registration(Some(supporting))), "{supporting:?} supports retrieveEntity");
        }
        assert!(retrieval.admits(&registration(None)), "an absent operations member is federationOps");
        for unsupporting in [&["queryEntity"][..], &["queryBatch"], &["queryEntity", "queryBatch"], &["updateOps"]] {
            assert!(
                !retrieval.admits(&registration(Some(unsupporting))),
                "{unsupporting:?} does not support retrieveEntity"
            );
        }

        let query = RegistrationServing::EntityQuery(ReadIntent::Query);
        assert!(query.admits(&registration(Some(&["queryEntity"]))));
        assert!(query.admits(&registration(Some(&["queryBatch"]))));
        assert!(!query.admits(&registration(Some(&["retrieveEntity"]))));
    }
    /// A registration carrying `properties` beside its clause 5.2.9 members.
    fn registration_with(id: &str, properties: &sonic_rs::Value) -> ContextSourceRegistration {
        let mut document = json!({
            "id": id,
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": "inclusive",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        if let (Some(members), Some(added)) = (document.as_object_mut(), properties.as_object()) {
            for (name, value) in added {
                members.insert(name, value.clone());
            }
        }
        sonic_rs::from_value(&document).expect("valid registration")
    }

    /// Clause 4.9: a context source filter reads the Context Source Properties
    /// a registration adds and its own clause 5.2.9 members, each by the name
    /// the filter expands to under the request context.
    #[tokio::test]
    async fn a_source_filter_selects_by_the_properties_a_registration_carries() {
        let alpha = registration_with(
            "urn:ngsi-ld:csr:alpha",
            &json!({"https://example.org/sourceGroup": {"type": "Property", "value": "alpha"}}),
        );
        let beta = registration_with("urn:ngsi-ld:csr:beta", &json!({"https://example.org/sourceGroup": "beta"}));
        let service = offline_service(vec![alpha, beta]);
        let context =
            ContextSpec::from_body(JsonLiteral::admit(&json!({"sourceGroup": "https://example.org/sourceGroup"}).to_string()).expect("an admissible literal"));
        let selected = |q: &'static str| {
            let service = &service;
            let context = &context;
            async move {
                let prepared = service.engine().prepare_term_context(context);
                let filter = FilterReading::of(
                    &expand_filter(
                        q.parse::<Filter<Written>>().expect("the filter parses"),
                        &JsonKeyAttributes::default(),
                        &ContextualExpander::new(service.engine(), &prepared),
                    )
                    .await
                    .expect("the filter expands"),
                    LanguageMatching::TagEquality,
                );
                service
                    .select_registrations(
                        context,
                        RegistrationSelection {
                            selectors: &[],
                            reach: SourceReach::Every,
                            csf: Some(&filter),
                            scope_q: None,
                            geo: None,
                            dataset: None,
                            serving: RegistrationServing::Operation(ForwardingOperation::QueryEntity),
                            mode_filter: CsrModeFilter::All,
                            entity_map: EntityMapInUse::None,
                        },
                    )
                    .await
                    .expect("the selection runs")
                    .into_iter()
                    .map(|registration| registration.id.to_string())
                    .collect::<Vec<_>>()
            }
        };
        pretty_assertions::assert_eq!(selected("sourceGroup==\"alpha\"").await, vec!["urn:ngsi-ld:csr:alpha"]);
        pretty_assertions::assert_eq!(selected("sourceGroup==\"beta\"").await, vec!["urn:ngsi-ld:csr:beta"]);
        pretty_assertions::assert_eq!(selected("mode==\"inclusive\"").await.len(), 2);
        pretty_assertions::assert_eq!(selected("sourceGroup==\"gamma\"").await, Vec::<String>::new());
    }

    /// Clauses 4.3.6.1 and 5.10.2.4: a registration located where no Entity
    /// the geoquery matches can be is not contacted; one declaring no location
    /// may serve any area.
    #[tokio::test]
    async fn a_geoquery_selects_the_registrations_whose_location_may_hold_a_match() {
        let madrid = registration_with("urn:ngsi-ld:csr:madrid", &json!({"location": {"type": "Point", "coordinates": [-3.7, 40.4]}}));
        let berlin = registration_with("urn:ngsi-ld:csr:berlin", &json!({"location": {"type": "Point", "coordinates": [13.4, 52.5]}}));
        let anywhere = registration_with("urn:ngsi-ld:csr:anywhere", &json!({}));
        let service = offline_service(vec![madrid, berlin, anywhere]);
        let near_madrid = near_madrid();
        let selected: Vec<String> = service
            .select_registrations(
                &ContextSpec::none(),
                RegistrationSelection {
                    selectors: &[],
                    reach: SourceReach::Every,
                    csf: None,
                    scope_q: None,
                    geo: Some(&near_madrid),
                    dataset: None,
                    serving: RegistrationServing::Operation(ForwardingOperation::QueryEntity),
                    mode_filter: CsrModeFilter::All,
                    entity_map: EntityMapInUse::None,
                },
            )
            .await
            .expect("the selection runs")
            .into_iter()
            .map(|registration| registration.id.to_string())
            .collect();
        pretty_assertions::assert_eq!(selected, vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:anywhere"]);
    }

    fn near_madrid() -> CompiledGeoQuery {
        CompiledGeoQuery::new(
            "near;maxDistance==100000".parse().expect("a valid georel"),
            sonic_rs::from_value(&json!({"type": "Point", "coordinates": [-3.7, 40.4]})).expect("a valid point"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
        )
    }

    /// The store narrows by the geoquery's box, so the selection hands it the
    /// geoquery, and the typed judgement still drops what the box keeps.
    #[tokio::test]
    async fn a_geo_query_is_handed_to_the_store_preselect() {
        let madrid = registration_with("urn:ngsi-ld:csr:madrid", &json!({"location": {"type": "Point", "coordinates": [-3.7, 40.4]}}));
        let berlin = registration_with("urn:ngsi-ld:csr:berlin", &json!({"location": {"type": "Point", "coordinates": [13.4, 52.5]}}));
        let anywhere = registration_with("urn:ngsi-ld:csr:anywhere", &json!({}));
        let store = Arc::new(FixedRegistrationStore::new(vec![madrid, berlin, anywhere]));
        let service = offline_service_over(Arc::clone(&store));
        let near_madrid = near_madrid();
        let selected = service
            .select_registrations(
                &ContextSpec::none(),
                RegistrationSelection {
                    geo: Some(&near_madrid),
                    ..unfiltered()
                },
            )
            .await
            .expect("the selection runs");
        pretty_assertions::assert_eq!(store.asked_geo(), vec![Some(near_madrid)]);
        pretty_assertions::assert_eq!(identifiers(selected), vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:anywhere"]);
    }

    /// Clause 5.10.2.4: an L-shaped `location` whose box holds (1.5, 1.5)
    /// and whose area does not holds no location `within` the square around
    /// it, so the registration a box preselect keeps is not contacted.
    #[tokio::test]
    async fn a_registration_the_preselect_keeps_is_still_judged_exactly() {
        let l_shaped = registration_with(
            "urn:ngsi-ld:csr:l-shaped",
            &json!({"location": {"type": "Polygon", "coordinates": [[[0.0, 0.0], [2.0, 0.0], [2.0, 0.5], [0.5, 0.5], [0.5, 2.0], [0.0, 2.0], [0.0, 0.0]]]}}),
        );
        let service = offline_service(vec![l_shaped]);
        let around = CompiledGeoQuery::new(
            "within".parse().expect("a valid georel"),
            sonic_rs::from_value(&json!({"type": "Polygon", "coordinates": [[[1.4, 1.4], [1.6, 1.4], [1.6, 1.6], [1.4, 1.6], [1.4, 1.4]]]}))
                .expect("a valid polygon"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
        );
        let selected = service
            .select_registrations(
                &ContextSpec::none(),
                RegistrationSelection {
                    geo: Some(&around),
                    ..unfiltered()
                },
            )
            .await
            .expect("the selection runs");
        pretty_assertions::assert_eq!(identifiers(selected), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_query_without_a_geo_query_hands_none_to_the_preselect() {
        let store = Arc::new(FixedRegistrationStore::new(vec![registration_with("urn:ngsi-ld:csr:anywhere", &json!({}))]));
        let service = offline_service_over(Arc::clone(&store));
        let selected = service
            .select_registrations(&ContextSpec::none(), unfiltered())
            .await
            .expect("the selection runs");
        pretty_assertions::assert_eq!(store.asked_geo(), vec![None]);
        pretty_assertions::assert_eq!(identifiers(selected), vec!["urn:ngsi-ld:csr:anywhere"]);
    }

    /// A query selection naming nothing beyond the operation.
    fn unfiltered<'a>() -> RegistrationSelection<'a> {
        RegistrationSelection {
            selectors: &[],
            reach: SourceReach::Every,
            csf: None,
            scope_q: None,
            geo: None,
            dataset: None,
            serving: RegistrationServing::Operation(ForwardingOperation::QueryEntity),
            mode_filter: CsrModeFilter::All,
            entity_map: EntityMapInUse::None,
        }
    }

    fn identifiers(registrations: Vec<ContextSourceRegistration>) -> Vec<String> {
        registrations.into_iter().map(|registration| registration.id.to_string()).collect()
    }

    /// Clause 5.12: a request naming a `datasetId` is forwarded to a
    /// registration declaring one it shares or declaring none, and never to one
    /// declaring only others; one naming none reaches them all.
    #[tokio::test]
    async fn a_dataset_id_selects_the_registrations_sharing_it_or_declaring_none() {
        let a = registration_with("urn:ngsi-ld:csr:a", &json!({"datasetId": ["urn:ngsi-ld:Dataset:a"]}));
        let b = registration_with("urn:ngsi-ld:csr:b", &json!({"datasetId": ["urn:ngsi-ld:Dataset:b"]}));
        let undeclared = registration_with("urn:ngsi-ld:csr:undeclared", &json!({}));
        let service = offline_service(vec![a, b, undeclared]);
        let selected = |raw: &'static [&'static str]| {
            let service = &service;
            async move {
                let requested: Vec<DatasetSelector> = raw.iter().map(|selector| selector.parse().expect("a valid datasetId")).collect();
                identifiers(
                    service
                        .select_registrations(
                            &ContextSpec::none(),
                            RegistrationSelection {
                                dataset: (!requested.is_empty()).then_some(requested.as_slice()),
                                ..unfiltered()
                            },
                        )
                        .await
                        .expect("the selection runs"),
                )
            }
        };
        pretty_assertions::assert_eq!(
            selected(&["urn:ngsi-ld:Dataset:a"]).await,
            vec!["urn:ngsi-ld:csr:a", "urn:ngsi-ld:csr:undeclared"]
        );
        pretty_assertions::assert_eq!(
            selected(&["urn:ngsi-ld:Dataset:a", "urn:ngsi-ld:Dataset:b"]).await,
            vec!["urn:ngsi-ld:csr:a", "urn:ngsi-ld:csr:b", "urn:ngsi-ld:csr:undeclared"]
        );
        pretty_assertions::assert_eq!(selected(&["@none"]).await, vec!["urn:ngsi-ld:csr:undeclared"]);
        pretty_assertions::assert_eq!(
            selected(&[]).await,
            vec!["urn:ngsi-ld:csr:a", "urn:ngsi-ld:csr:b", "urn:ngsi-ld:csr:undeclared"]
        );
    }

    /// Table 5.2.9-1 and clause 5.12: a registration whose declared Scopes the
    /// Scope query matches none of is not contacted; one declaring no `scope`
    /// may hold a matching Entity and is.
    #[tokio::test]
    async fn a_scope_query_selects_the_matching_and_the_unscoped_registrations() {
        let madrid = registration_with("urn:ngsi-ld:csr:madrid", &json!({"scope": ["/Madrid"]}));
        let berlin = registration_with("urn:ngsi-ld:csr:berlin", &json!({"scope": ["/Berlin"]}));
        let unscoped = registration_with("urn:ngsi-ld:csr:unscoped", &json!({}));
        let service = offline_service(vec![madrid, berlin, unscoped]);
        let scope_q = "/Madrid".parse::<ScopeQuery>().expect("a valid scope query");
        let selected = service
            .select_registrations(
                &ContextSpec::none(),
                RegistrationSelection {
                    scope_q: Some(&scope_q),
                    ..unfiltered()
                },
            )
            .await
            .expect("the selection runs");
        pretty_assertions::assert_eq!(identifiers(selected), vec!["urn:ngsi-ld:csr:madrid", "urn:ngsi-ld:csr:unscoped"]);
    }

    /// Table 5.2.9-1: a registration whose `expiresAt` has passed is no
    /// longer valid, so an `EntityMap` naming it does not bring it back
    /// (clause 5.12 last paragraph).
    #[tokio::test]
    async fn an_expired_registration_named_by_an_entity_map_is_not_contacted() {
        let expired = registration_with("urn:ngsi-ld:csr:expired", &json!({"expiresAt": instant_text(Utc::now() - Duration::hours(1))}));
        let live = registration_with("urn:ngsi-ld:csr:live", &json!({"expiresAt": instant_text(Utc::now() + Duration::hours(1))}));
        let service = offline_service(vec![expired, live]);
        let mut map = EntityMap::local(
            "urn:ngsi-ld:EntityMap:1".parse().expect("a valid identifier"),
            Utc::now() + Duration::hours(1),
            [],
        );
        for registration in ["urn:ngsi-ld:csr:expired", "urn:ngsi-ld:csr:live"] {
            map.add_remote_entities(
                &registration.parse().expect("a valid identifier"),
                ["urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")],
            );
        }
        let selected = service
            .select_registrations(
                &ContextSpec::none(),
                RegistrationSelection {
                    entity_map: EntityMapInUse::Referenced(&map),
                    ..unfiltered()
                },
            )
            .await
            .expect("the selection runs");
        pretty_assertions::assert_eq!(identifiers(selected), vec!["urn:ngsi-ld:csr:live"]);
    }

    /// Clause 5.6.21.4: a purge answers for a matching registration that does
    /// not advertise `purgeEntity`, so its selection keeps one advertising no
    /// write at all.
    #[test]
    fn an_unchecked_selection_keeps_a_registration_whatever_it_advertises() {
        assert!(RegistrationServing::Unchecked.admits(&registration(Some(&["retrieveEntity"]))));
        assert!(RegistrationServing::Unchecked.admits(&registration(None)));
    }
}
