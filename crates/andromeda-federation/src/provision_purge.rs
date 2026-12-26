//! Federated Purge Entities (clause 5.6.21.4, bound to `DELETE /entities`
//! by clause 6.4.3.3).
//!
//! Unless the request is local, the purge is forwarded to every matching
//! registration that advertises `purgeEntity`; a proxied registration that
//! matches without advertising it fails with a Conflict, as it would for any
//! other write it cannot perform (clause 5.6.21.4).

use crate::{
    FederationService,
    answer_body::AnswerBody,
    error::FederationError,
    expanded_registration_filters::ExpandedRegistrationFilters,
    forwarded_query::{client_purge::ClientPurge, client_query::ClientQuery, purge_selection::PurgeSelection, registration_purges::RegistrationPurges},
    forwarded_write::PlannedWrite,
    multi_status_body::MultiStatusBody,
    operation::ForwardingOperation,
    outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
    provision::{is_proxied, proxied_mode},
    purge_turns::{DuePurge, PurgeTarget, PurgeTurn, PurgeTurns},
    registration_selection::{RegistrationSelection, RegistrationServing},
    request::{CsrModeFilter, EntityMapInUse, TriggeringRequest},
    source_key::SourceKey,
    source_reach::SourceReach,
    term_resolver::TermResolver,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    registration::ContextSourceRegistration,
    registration_matching::{entity_specification::EntitySpecification, match_specification::RegistrationMatchSpecification},
};
use andromeda_ngsi_ld_problem_details::batch_operation::BatchOperationResult;
use andromeda_ngsi_ld_query::projection::purge::PurgeMode;
use andromeda_ngsi_ld_request::query::entity::parameters::EntityQueryParameters;
use std::{
    collections::{HashMap, HashSet},
    slice,
};
use tracing::debug;
use url::form_urlencoded;

/// Parameters for forwarding a purge.
pub struct ForwardPurgeRequest<'a> {
    /// The Query Entities selection the purge runs (clause 5.6.21.4), its
    /// identifiers already narrowed by a referenced Entity Map: its selector is
    /// matched by clause 5.12 and its Scope query against each registration's
    /// `scope`. The `datasetId`s it may name, under the `purge_dataset_scope`
    /// extension, restrict the sources: a registration listing `datasetId`s is
    /// contacted for those of them it lists alone, as for Delete Attribute (clauses
    /// 4.3.6.1 and 5.12).
    pub query: &'a EntityQueryParameters,
    /// The selection's context source filter and geoquery, expanded under
    /// `context`, which a registration has to pass to be contacted.
    pub filters: &'a ExpandedRegistrationFilters,
    /// What the purge deletes of each entity.
    pub mode: &'a PurgeMode,
    /// The identifiers the query selected locally; a registration's failure is
    /// reported against the ones it covers.
    pub local_ids: &'a [Identifier],
    /// The client's query string; its `local` parameter is not forwarded
    /// (clause 6.3.18 binds it to this broker's own forwarding decision).
    pub query_string: &'a str,
    /// The Entity Map the purge runs under (clause 5.5.14): when a map is
    /// referenced, the fan-out is fixed to its registrations and each forwarded
    /// DELETE carries the map that source is linked to, exactly as a forwarded
    /// query or retrieval does.
    pub entity_map: EntityMapInUse<'a>,
    /// The JSON-LD context the triggering request resolved to.
    pub context: &'a ContextSpec,
    /// The request that triggered this forwarding.
    pub triggering: TriggeringRequest<'a>,
}

/// What one purge forwarded to a registration came to. A registration is sent several
/// where its entries narrow the types to different identifiers, or where the names of
/// its entities fit no URL together.
pub struct ForwardedPurgeResult {
    /// The forwarding attempt.
    pub result: ForwardedWriteResult,
    /// The entities a failure of this purge is reported against (Table 5.2.17-1
    /// needs an `entityId` per error): the ones it asked for, as far as they are
    /// known here, else its registration.
    pub reported_ids: Vec<Identifier>,
}

impl ForwardedPurgeResult {
    /// What the source said of each entity, `None` where it completed or failed the purge
    /// as a whole.
    #[must_use]
    pub const fn batch_result(&self) -> Option<&BatchOperationResult> {
        match &self.result.outcome {
            ForwardedWriteOutcome::Completed {
                body: AnswerBody::BatchResult(result),
                ..
            } => Some(result),
            ForwardedWriteOutcome::Completed {
                body: AnswerBody::Absent | AnswerBody::Text(_) | AnswerBody::UpdateResult(_) | AnswerBody::Problem(_),
                ..
            }
            | ForwardedWriteOutcome::RemoteHttpFailure { .. }
            | ForwardedWriteOutcome::Transport(_)
            | ForwardedWriteOutcome::LoopDetected
            | ForwardedWriteOutcome::NotAdvertised
            | ForwardedWriteOutcome::UpsertFollowUpNotAdvertised => None,
        }
    }

    /// Whether something it asked for is left at the source, which failed the purge or
    /// completed it in part (clause 5.6.21.4).
    #[must_use]
    pub fn is_incomplete(&self) -> bool {
        self.result.is_failure() || self.batch_result().is_some_and(|result| !result.errors.is_empty())
    }

    /// Whether it left something of the entity `id`, one it asked for: it failed as a
    /// whole, or the source reports the entity.
    pub(crate) fn has_left(&self, id: &Identifier) -> bool {
        let is_reported = |result: &BatchOperationResult| result.errors.iter().any(|error| error.entity_id.as_str() == id.as_str());
        self.result.is_failure() || self.batch_result().is_some_and(is_reported)
    }

    /// Take `ids` out of the entities the source reports as purged.
    pub(crate) fn withhold(&mut self, ids: &HashSet<Identifier>) {
        if let ForwardedWriteOutcome::Completed {
            body: AnswerBody::BatchResult(result),
            ..
        } = &mut self.result.outcome
        {
            result.success.retain(|id| !ids.contains(id));
        }
    }
}

/// The parameters of the client's query that every source is sent alike: all but
/// `local`, which binds this broker's own forwarding decision (clause 6.3.18), and
/// the `id`, `idPattern`, `type`, `drop`, `keep` and `datasetId` its registration narrows.
fn unnarrowed_parameters(query_string: &str) -> String {
    let is_kept = |name: &str| !matches!(name, "local" | "id" | "idPattern" | "type" | "drop" | "keep" | "datasetId");
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.extend_pairs(form_urlencoded::parse(query_string.as_bytes()).filter(|(name, _)| is_kept(name)));
    serializer.finish()
}

/// Those of `local_ids` that `csr` covers.
fn covered_ids(csr: &ContextSourceRegistration, local_ids: &[Identifier]) -> Vec<Identifier> {
    local_ids
        .iter()
        .filter(|id| {
            let entity = EntitySpecification::of_entity(&[], id);
            RegistrationMatchSpecification::<AttributeName> {
                entities: slice::from_ref(&entity),
                attributes: &[],
            }
            .covers(csr)
        })
        .cloned()
        .collect()
}

/// The identifiers a failure to purge anything of `csr` is reported against: the
/// locally selected ones it covers, else the ones its information names, else its own.
fn reported_ids(csr: &ContextSourceRegistration, covered: Vec<Identifier>) -> Vec<Identifier> {
    if !covered.is_empty() {
        return covered;
    }
    let declared = csr
        .coverage
        .information
        .iter()
        .flat_map(|information| information.entities.iter().flatten())
        .filter_map(|selector| selector.id.clone())
        .collect::<Vec<_>>();
    if !declared.is_empty() {
        return declared;
    }
    vec![csr.id.clone()]
}

impl FederationService {
    /// Forward a purge to every matching registration.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Query`] when the query's entity type
    /// cannot be expanded against the request's context, and
    /// [`FederationError::Registration`] when the matching registrations
    /// cannot be read. A registration that refuses the purge does not fail
    /// the call: its refusal is reported as a [`ForwardedPurgeResult`].
    pub async fn forward_purge(&self, target: &ContextTarget, request: ForwardPurgeRequest<'_>) -> Result<Vec<ForwardedPurgeResult>, FederationError> {
        if !target.permits_federation() {
            return Ok(Vec::new());
        }
        if self.is_loop_detected(request.triggering.via) {
            debug!("Loop detected in Via header chain, skipping purge forwarding");
            return Ok(Vec::new());
        }
        // Clause 5.5.14: a map fixes the entities to be considered, so a purge under
        // one that names none of them has nothing to ask a source for.
        if request.entity_map.referenced().is_some() && request.query.id.as_deref().is_none_or(<[Identifier]>::is_empty) {
            return Ok(Vec::new());
        }
        let resolver = TermResolver::new(&self.engine, request.context);
        let client_query = ClientQuery::EntityQuery(request.query);
        // Clause 5.5.14 (and clause 5.12, last paragraph): a referenced map fixes
        // the sources this purge contacts to the map's own registrations, in
        // place of clause 5.12 matching, exactly as a forwarded query does.
        let csrs = self
            .select_registrations(
                request.context,
                RegistrationSelection {
                    selectors: &client_query.selectors(),
                    reach: SourceReach::Every,
                    csf: request.filters.csf(),
                    scope_q: client_query.scope_q(),
                    geo: request.filters.geo(),
                    dataset: client_query.dataset_ids(),
                    // A matching proxied registration that does not advertise
                    // `purgeEntity` is a Conflict (clause 5.6.21.4), so the
                    // operation is checked per registration below.
                    serving: RegistrationServing::Unchecked,
                    // Clause 4.3.6.2: an auxiliary source only supplements
                    // retrieval and never receives a write.
                    mode_filter: CsrModeFilter::ExcludeAuxiliary,
                    entity_map: request.entity_map,
                },
            )
            .await?;
        let rest = unnarrowed_parameters(request.query_string);
        let purge = ClientPurge::of(request.mode, request.query, &resolver).await?;

        let mut asked = Vec::with_capacity(csrs.len());
        for csr in &csrs {
            let purges = self.purges(csr, client_query, &purge, request.context, &resolver, &rest).await;
            asked.push((csr, purges));
        }
        let mut last_at: HashMap<SourceKey<'_>, usize> = HashMap::new();
        for (csr, purges) in asked.iter().filter(|(csr, _)| ForwardingOperation::PurgeEntity.matches(csr)) {
            *last_at.entry(SourceKey::of(csr)).or_default() += purges.as_ref().map_or(0, RegistrationPurges::last_count);
        }

        let mut results = Vec::new();
        let mut turns = PurgeTurns::default();
        for (csr, purges) in asked {
            let covered = covered_ids(csr, request.local_ids);
            if purges.as_ref().is_ok_and(RegistrationPurges::is_empty) {
                // Like Delete Attribute, a purge matches no registration that declares
                // none of the Attributes it deletes, so none refuses it either.
                debug!(registration = %csr.id, "the purge deletes nothing the registration covers");
            } else if ForwardingOperation::PurgeEntity.matches(csr) {
                // Clause 5.5.14: the source is told the map it is linked to under
                // the map in use, so it joins the same unitary sequence the query
                // that built the map did.
                let linked_map = request.entity_map.location_for(&csr.id).cloned();
                let source = SourceKey::of(csr);
                let shares_the_last_turn = last_at.get(&source).is_some_and(|count| *count > 1);
                let due = |url, selection, reported_ids| DuePurge {
                    target: PurgeTarget {
                        source: source.clone(), // clone: every purge of the registration goes there
                        selection,
                    },
                    write: PlannedWrite {
                        registration: csr.clone(), // clone: one write for each purge the registration is sent
                        url,
                        method: reqwest::Method::DELETE,
                        body: None,
                        attributes: Vec::new(),
                        context: request.context,
                        triggering: request.triggering,
                        linked_map: linked_map.clone(), // clone: every write names the map
                        multi_status: MultiStatusBody::of(ForwardingOperation::PurgeEntity),
                    },
                    reported_ids,
                };
                let purges = purges.map(|purges| if shares_the_last_turn { purges.apart() } else { purges });
                match purges.and_then(|purges| purges.addressed(csr.access.endpoint.url())) {
                    Ok(purges) => {
                        let (urls, selections): (Vec<_>, Vec<_>) = purges.into_iter().unzip();
                        let reported = PurgeSelection::reported_ids(&selections, &covered, &csr.id);
                        for ((url, selection), reported_ids) in urls.into_iter().zip(selections).zip(reported) {
                            turns.push(selection.turn(), due(Ok(url), Some(selection), reported_ids));
                        }
                    }
                    Err(error) => turns.push(PurgeTurn::First, due(Err(error), None, reported_ids(csr, covered))),
                }
            } else if is_proxied(csr) {
                results.push(ForwardedPurgeResult {
                    result: ForwardedWriteResult {
                        registration_id: csr.id.clone(), // clone: the result outlives the registrations that were read
                        mode: proxied_mode(csr),
                        outcome: ForwardedWriteOutcome::NotAdvertised,
                        attributes: Vec::new(),
                    },
                    reported_ids: reported_ids(csr, covered),
                });
            }
        }
        results.extend(self.purge_in_turns(turns).await);
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use crate::provision_purge::{covered_ids, reported_ids, unnarrowed_parameters};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::{Value, json};

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("valid URI")
    }

    fn registration(information: &Value) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": "redirect",
            "information": [information],
            "operations": ["purgeEntity"],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// The registration narrows `id`, `idPattern`, `type`, `drop`, `keep` and
    /// `datasetId`, and `local` is this broker's own; every other parameter travels as
    /// the client wrote it.
    #[test]
    fn a_source_is_sent_every_parameter_its_registration_does_not_narrow() {
        pretty_assertions::assert_eq!(
            unnarrowed_parameters("type=Vehicle&id=urn:v:1&idPattern=urn:v:.*&local=false&q=speed%3E5&drop=speed&datasetId=urn:d:1&deleteAll=false"),
            "q=speed%3E5&deleteAll=false"
        );
        pretty_assertions::assert_eq!(unnarrowed_parameters("local=true&keep=speed"), "");
    }

    #[test]
    fn a_failure_is_reported_against_the_covered_local_ids_then_the_declared_ids_then_the_registration() {
        let by_id = registration(&json!({"entities": [{"id": "urn:ngsi-ld:Vehicle:1", "type": "https://example.org/Vehicle"}]}));
        let local = [uri("urn:ngsi-ld:Vehicle:1"), uri("urn:ngsi-ld:Vehicle:2")];
        pretty_assertions::assert_eq!(reported_ids(&by_id, covered_ids(&by_id, &local)), vec![uri("urn:ngsi-ld:Vehicle:1")]);
        pretty_assertions::assert_eq!(reported_ids(&by_id, covered_ids(&by_id, &[])), vec![uri("urn:ngsi-ld:Vehicle:1")]);
        let by_type = registration(&json!({"entities": [{"type": "https://example.org/Vehicle"}]}));
        pretty_assertions::assert_eq!(reported_ids(&by_type, covered_ids(&by_type, &[])), vec![uri("urn:ngsi-ld:csr:1")]);
        pretty_assertions::assert_eq!(reported_ids(&by_type, covered_ids(&by_type, &local)), local.to_vec());
    }
}
