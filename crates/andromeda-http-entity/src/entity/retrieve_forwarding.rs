//! The distributed part of a single-entity retrieval: the two clause 5.7.1.4
//! forwarding phases and what they bring back.
//!
//! A source is told the `attrs` and the `datasetId`s, and never the `pick` or
//! the `omit`, so clause 5.7.1.5 reduces the entity here, once every holder's
//! part is merged.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::query::answer_list::AnswerList;
use andromeda_entity_map::contribution::SourceContribution;
use andromeda_failure_classification::forwarding_failure::local_federation_failure;
use andromeda_federation::{
    FederationService,
    entity_result::{collect_warnings, contributions_of, merge_retrieve_results},
    error::FederationError,
    forwarded_query::client_query::ClientQuery,
    matched_registrations::PhasedRegistrations,
    outcome::{ForwardReadOutcome, ForwardedEntities},
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest, TriggeringRequest},
    source_reach::SourceReach,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_http_response::{declined_representation::single_source_declined, problem_response::ProblemResponse};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::source_merge::SourceMerge;
use andromeda_ngsi_ld_request::entity::GetEntityParams;
use axum::http::Uri as HttpUri;
use chrono::{DateTime, Utc};
use tracing::warn;

/// What the distributed part of a retrieval brought back (clause 5.7.1.4).
pub(crate) struct ForwardedRetrieval {
    /// The entity, merged on the model from every holder and reduced to the
    /// request's list; `None` when nobody holds it or the list leaves it
    /// unanswered.
    pub(crate) entity: Option<ReceivedState>,
    /// The clause 6.3.17 warnings of both forwarding phases.
    pub(crate) warnings: Vec<NgsiLdWarning>,
    /// What each source contributed to the map of the request (clause 5.2.39).
    pub(crate) contributions: Vec<SourceContribution>,
}

/// The two clause 5.7.1.4 forwarding phases of one retrieval: the exclusive,
/// redirect and inclusive sources first, then the auxiliary ones (clause
/// 4.3.6.2).
pub(crate) struct RetrieveForwarding<'a> {
    /// The forwarding policy.
    pub(crate) forwarding: &'a FederationService,
    /// Live or snapshot branch selected for the request.
    pub(crate) target: &'a ContextTarget,
    /// The request URI problem responses name.
    pub(crate) uri: &'a HttpUri,
    /// The entity being retrieved.
    pub(crate) entity_id: &'a Identifier,
    /// The retrieval parameters as the client wrote them.
    pub(crate) params: &'a GetEntityParams,
    /// The request's JSON-LD context.
    pub(crate) context: &'a ContextSpec,
    /// The triggering request's `Via` chain and headers.
    pub(crate) triggering: TriggeringRequest<'a>,
    /// The `EntityMap` the retrieval runs under.
    pub(crate) entity_map: EntityMapInUse<'a>,
    /// The `attrs`, `pick` or `omit` the merged entity is answered by.
    pub(crate) list: AnswerList<'a>,
}

impl RetrieveForwarding<'_> {
    /// Run both phases over the registrations `phased` the retrieval
    /// matched, merged onto whatever the broker holds itself.
    ///
    /// A source that could not be reached is a clause 6.3.17 warning, never a
    /// failure of the retrieval.
    ///
    /// # Errors
    ///
    /// Returns the answer of the one proxied source that declined the
    /// representation (Table 6.4.3.2-3), which is the operation's answer, and
    /// the 503 of a registration store that is saturated or unreachable.
    pub(crate) async fn run(&self, phased: PhasedRegistrations, local_entity: Option<ReceivedState>) -> Result<ForwardedRetrieval, ProblemResponse> {
        let asked = phased.primary_retrieval(self.params, self.entity_map);
        let primary = self.phase(phased.primary, self.request(&asked.params, asked.entity_map)).await?;
        if let Some(status) = primary.sources.single_source_status {
            return Err(single_source_declined(status, self.uri));
        }
        let mut warnings = collect_warnings(&primary.results);
        let mut contributions: Vec<SourceContribution> = contributions_of(&primary.results).collect();

        // Clause 5.7.1.4 answers ResourceNotFound only when no matching
        // registration applies, and a matching auxiliary one does: its sources
        // are asked even when nobody else held the entity, and their
        // Attributes fill whatever no other holder supplied.
        let auxiliary = self.phase(phased.auxiliary, self.request(self.params, self.entity_map)).await?;
        warnings.extend(collect_warnings(&auxiliary.results));
        contributions.extend(contributions_of(&auxiliary.results));
        Ok(ForwardedRetrieval {
            entity: answered_entity(local_entity, [primary.results, auxiliary.results], self.list, Utc::now()),
            warnings,
            contributions,
        })
    }

    /// The forwarded retrieval by `params`, its sources told of `entity_map`.
    const fn request<'b>(&'b self, params: &'b GetEntityParams, entity_map: EntityMapInUse<'b>) -> ForwardRetrieveRequest<'b> {
        ForwardRetrieveRequest {
            entity_id: self.entity_id,
            reach: SourceReach::Every,
            client_query: ClientQuery::EntityRetrieve { id: self.entity_id, params },
            context: self.context,
            triggering: self.triggering,
            mode_filter: CsrModeFilter::All,
            entity_map,
        }
    }

    /// Read the registrations the retrieval matches, split by phase, once for
    /// both phases.
    ///
    /// # Errors
    ///
    /// Returns the 503 of a registration store that is saturated or
    /// unreachable: registrations this broker's own store could not read fail
    /// the retrieval rather than hide every source.
    pub(crate) async fn matched(&self) -> Result<PhasedRegistrations, ProblemResponse> {
        match self.forwarding.match_retrieve(self.target, &self.request(self.params, self.entity_map)).await {
            Ok(matched) => Ok(matched.into_phases()),
            Err(error) => self.failed(&error).map(|()| PhasedRegistrations::default()),
        }
    }

    /// One forwarding phase, sending `request` to the registrations it contacts.
    ///
    /// A source that could not be reached leaves the phase empty.
    async fn phase(
        &self,
        registrations: Vec<ContextSourceRegistration>,
        request: ForwardRetrieveRequest<'_>,
    ) -> Result<ForwardReadOutcome<ForwardedEntities>, ProblemResponse> {
        match self.forwarding.forward_retrieve(self.target, request, registrations).await {
            Ok(outcome) => Ok(outcome),
            Err(error) => self.failed(&error).map(|()| ForwardReadOutcome::empty()),
        }
    }

    /// The failure of a forwarding step: the failure of this broker's own
    /// store is the retrieval's, while retrieve forwarding is best-effort for
    /// a source that cannot be reached, which is only logged.
    fn failed(&self, error: &FederationError) -> Result<(), ProblemResponse> {
        if let Some(report) = local_federation_failure(error) {
            // clone: the problem response owns the request URI it names
            return Err(ProblemResponse::classified(report, self.uri.clone()));
        }
        warn!(%error, "context source forwarding failed during the entity retrieval");
        Ok(())
    }
}

/// The entity a retrieval answers with at `now`: the version this broker holds,
/// merged with the answers of each of the `phases` in turn and reduced to
/// `list`, or `None` when nobody holds it or the list leaves it unanswered
/// (clauses 5.7.1.4 and 5.7.1.5).
fn answered_entity(held: Option<ReceivedState>, phases: [Vec<ForwardedEntities>; 2], list: AnswerList<'_>, now: DateTime<Utc>) -> Option<ReceivedState> {
    phases
        .into_iter()
        .fold(held, merge_retrieve_results)
        .and_then(|merged| list.answered_entity(merged, now))
}

/// Whether what the sources of a retrieval answer can be merged into the
/// entity it returns: when a registration matched in either phase of
/// `phased`, which is `None` for a retrieval that forwards nothing.
pub(crate) fn source_merge(phased: Option<&PhasedRegistrations>) -> SourceMerge {
    if phased.is_some_and(|phased| !phased.primary.is_empty() || !phased.auxiliary.is_empty()) {
        SourceMerge::Merged
    } else {
        SourceMerge::Unmerged
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::retrieve_forwarding::{answered_entity, source_merge};
    use andromeda_entity::query::answer_list::AnswerList;
    use andromeda_federation::{matched_registrations::PhasedRegistrations, outcome::ForwardedEntities};
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_model::{
        entity_system_times::EntitySystemTimes,
        registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    };
    use andromeda_ngsi_ld_query::{
        dataset_selector::{DatasetFilter, DatasetSelector},
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
        source_merge::SourceMerge,
    };
    use chrono::Utc;
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::sync::Arc;

    fn iri(name: &str) -> IriBuf {
        IriBuf::new(format!("https://example.com/{name}")).expect("a valid IRI")
    }

    /// The part of a Vehicle a holder has of the attributes `names`.
    fn part(names: &[&str]) -> ReceivedState {
        let mut document = json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.com/Vehicle"]}]);
        for name in names {
            document[0][iri(name).as_str()] =
                json!([{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]}]);
        }
        ReceivedState {
            state: EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }
    }

    /// What a source registered in `mode` answers of the Vehicle.
    fn answer(mode: ForwardingMode, names: &[&str]) -> Vec<ForwardedEntities> {
        vec![ForwardedEntities {
            registration_id: None,
            mode,
            information: Arc::default(),
            entities: vec![part(names)],
            warnings: Vec::new(),
            linked_map: None,
        }]
    }

    /// The names of the attributes the Vehicle is answered with, `None` when it
    /// is not found: held here with a `speed`, by an inclusive source with a
    /// `brand` and by an auxiliary one with a `colour`.
    fn answered_names(held_here: bool, list: AnswerList<'_>) -> Option<Vec<String>> {
        let phases = [answer(ForwardingMode::Inclusive, &["brand"]), answer(ForwardingMode::Auxiliary, &["colour"])];
        answered_entity(held_here.then(|| part(&["speed"])), phases, list, Utc::now())
            .map(|entity| entity.state.attributes().names().map(AttributeName::to_string).collect())
    }

    fn terms(names: &[&str]) -> Vec<ExpandedProjectionTerm> {
        names
            .iter()
            .map(|name| ExpandedProjectionTerm::Attribute {
                iri: iri(name),
                linked: Vec::new(),
            })
            .collect()
    }

    /// Clause 5.7.1.5 reduces the entity by the `pick` and the `omit`, whoever
    /// holds the members they name, and one left without a member is not found.
    #[test]
    fn a_projection_reduces_what_every_holder_answered() {
        for (projection, here_and_there, there) in [
            (
                ExpandedProjection::builder().pick(terms(&["speed", "brand"])).build(),
                Some(vec!["https://example.com/brand", "https://example.com/speed"]),
                Some(vec!["https://example.com/brand"]),
            ),
            (
                ExpandedProjection::builder().pick(terms(&["speed"])).build(),
                Some(vec!["https://example.com/speed"]),
                None,
            ),
            (
                ExpandedProjection::builder().omit(terms(&["brand"])).build(),
                Some(vec!["https://example.com/colour", "https://example.com/speed"]),
                Some(vec!["https://example.com/colour"]),
            ),
        ] {
            let members = ProjectedMembers::of(&projection);
            let list = AnswerList::new(&projection, &[], &members, &DatasetFilter::Unfiltered);
            for (held_here, expected) in [(true, &here_and_there), (false, &there)] {
                let sorted = answered_names(held_here, list).map(|mut names| {
                    names.sort_unstable();
                    names
                });
                assert_eq!(
                    sorted.as_ref().map(|names| names.iter().map(String::as_str).collect()),
                    *expected,
                    "{projection:?}"
                );
            }
        }
    }

    /// Clause 5.7.1.4: an entity whose listed attribute a source holds in
    /// another dataset than the named one is found, and answered without it.
    #[test]
    fn an_entity_a_source_answers_without_an_attribute_is_found_beside_a_dataset() {
        let (projection, attrs) = (ExpandedProjection::default(), [iri("brand")]);
        let list = AnswerList::new(&projection, &attrs, &ProjectedMembers::Unconditional, &DatasetFilter::Unfiltered);
        let named: [DatasetSelector; 1] = ["urn:ngsi-ld:Dataset:a".parse().expect("a valid dataset selector")];
        for (list, found) in [(list.selected_at_holders(&named), true), (list, false)] {
            let phases = [answer(ForwardingMode::Inclusive, &[]), Vec::new()];
            assert_eq!(answered_entity(None, phases, list, Utc::now()).is_some(), found);
        }
    }

    /// A stored registration of Vehicles in `mode`.
    fn registration(mode: &str) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "Vehicle"}]}],
            "mode": mode,
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration")
    }

    #[test]
    fn a_retrieval_that_forwards_nothing_merges_nothing() {
        assert_eq!(source_merge(None), SourceMerge::Unmerged);
    }

    #[test]
    fn a_retrieval_no_registration_matched_merges_nothing() {
        assert_eq!(source_merge(Some(&PhasedRegistrations::default())), SourceMerge::Unmerged);
    }

    #[test]
    fn a_retrieval_a_primary_registration_matched_merges_its_answer() {
        let phased = PhasedRegistrations {
            primary: vec![registration("inclusive")],
            auxiliary: Vec::new(),
        };
        assert_eq!(source_merge(Some(&phased)), SourceMerge::Merged);
    }

    /// Clause 4.3.6.2: an auxiliary source's Attributes fill what no other
    /// holder supplied, so its answer is merged too.
    #[test]
    fn a_retrieval_an_auxiliary_registration_matched_merges_its_answer() {
        let phased = PhasedRegistrations {
            primary: Vec::new(),
            auxiliary: vec![registration("auxiliary")],
        };
        assert_eq!(source_merge(Some(&phased)), SourceMerge::Merged);
    }
}
