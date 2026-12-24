//! The states one page of a snapshot entity capture leaves in the Snapshot's
//! branch (clauses 5.16.1.4 and 5.7.2.4).
//!
//! Every entity of a page is taken whole before the query decides on it: a
//! local state merged with what the Context Sources answered for it, or an
//! entity only a source holds, with no instance whose `expiresAt` has passed
//! (clause 4.22). Under `splitEntities` no reader holds enough of an entity to
//! decide `q`, the geoquery, `scopeQ` or the Attribute list, so they are
//! decided here, on the whole entity, as Query Entities decides them on its
//! merged result (clauses 4.3.6 and 5.7.2.4). Each entity the query selects is
//! then reduced to its `attrs`, `pick` or `omit` (clause 5.7.2.5), whatever
//! holder it came from. A `q` term reads every instance of an attribute,
//! whatever its `datasetId`, and an instance's `createdAt` and `modifiedAt`
//! (clause 4.9), so an entity is narrowed to the instances the query selects,
//! and one a source contributed to is given the capture instant for the times
//! its holders left out, only once the query has selected it.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        captured_state::narrow_captured,
        execution::entity_query_failure,
        execution_failure::ExecutionFailure,
        forwarded_capture::ForwardedCapture,
        materialized_entities::AnsweredTimes,
        page_outcome::PageOutcome,
        source_shortfall::SourceShortfall,
        status::failure_detail,
    },
};
use andromeda_entity::query::answer_list::AnswerList;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::time::system_instant::SystemInstant;
use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
use andromeda_ngsi_ld_query::{dataset_selector::DatasetSelector, entity::compiled::CompiledEntityQuery};
use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingExceeded;
use andromeda_ngsi_ld_request::deferred_split_filters::DeferredSplitFilters;
use chrono::{DateTime, Utc};
use derive_more::{AsMut, AsRef};
use std::sync::Arc;

/// Where the state of a page's entity comes from, which decides how the
/// branch records it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StateOrigin {
    /// The local store alone holds it: the branch records the state as
    /// stored.
    Stored,
    /// A Context Source contributed to it: the branch records it with the times
    /// its holders answered, and the capture instant for one they left out.
    Received,
}

/// One entity of a captured page, before the query has selected it.
#[derive(AsMut, AsRef, Debug)]
pub(crate) struct CandidateEntity {
    /// The whole entity the query is decided on.
    #[as_mut]
    #[as_ref]
    pub(crate) state: EntityState,
    /// The entity's own clause 4.8 times, as its holders answered them.
    pub(crate) system_times: EntitySystemTimes,
    /// Where the state comes from.
    pub(crate) origin: StateOrigin,
}

/// One entity as the branch holds it.
#[derive(Debug)]
pub(crate) struct CapturedEntity {
    /// Its state.
    pub(crate) state: Arc<EntityState>,
    /// The clause 4.8 times its holders answered.
    pub(crate) times: AnsweredTimes,
    /// The state the branch holds of it already, which this one takes the place
    /// of; `None` for an entity the branch doesn't hold.
    pub(crate) replaces: Option<Arc<EntityState>>,
}

impl CandidateEntity {
    /// A local state no Context Source contributed to.
    pub(crate) fn stored(held: ReceivedState) -> CandidateEntity {
        let ReceivedState {
            state,
            system_times,
            linked: _,
        } = held;
        CandidateEntity {
            state,
            system_times,
            origin: StateOrigin::Stored,
        }
    }

    /// An entity a Context Source contributed to, merged across every holder.
    pub(crate) fn received(merged: ReceivedState) -> CandidateEntity {
        let ReceivedState {
            state,
            system_times,
            linked: _,
        } = merged;
        CandidateEntity {
            state,
            system_times,
            origin: StateOrigin::Received,
        }
    }
}

/// What selects and narrows the entities of one capture.
pub(super) struct CaptureSelection<'q> {
    /// The filters `splitEntities` holds back to the whole entities, `None`
    /// when every reader applies the query's filters itself.
    pub(super) deferred: Option<DeferredSplitFilters>,
    /// The `attrs`, `pick` or `omit` every captured entity is reduced to, as
    /// Query Entities answers it (clause 5.7.2.5).
    pub(super) list: AnswerList<'q>,
    /// The context the query is expanded under.
    pub(super) context: &'q ContextSpec,
    /// The datasets the query selects instances of, `None` when it names
    /// none.
    pub(super) dataset_ids: Option<&'q [DatasetSelector]>,
}

impl<'q> CaptureSelection<'q> {
    /// What selects and narrows the entities the capture of `compiled` holds,
    /// under the filters held back as `deferred`.
    ///
    /// A source told the whole query has selected its entities by the Attribute
    /// list before it kept the instances of `dataset_ids` alone (clause
    /// 5.7.2.4), and one of a query with filters held back was told neither.
    pub(super) fn of(
        compiled: &'q CompiledEntityQuery,
        deferred: Option<DeferredSplitFilters>,
        dataset_ids: Option<&'q [DatasetSelector]>,
        context: &'q ContextSpec,
    ) -> CaptureSelection<'q> {
        let list = AnswerList::of(compiled);
        CaptureSelection {
            list: match deferred {
                Some(_) => list,
                None => list.selected_at_holders(dataset_ids.unwrap_or_default()),
            },
            deferred,
            context,
            dataset_ids,
        }
    }

    /// Whether a hop of the `q` held back to the whole entities follows their
    /// Relationships, so that what it reaches is one for all of them.
    pub(super) fn follows_links(&self) -> bool {
        let q = self.deferred.as_ref().and_then(|deferred| deferred.q.as_ref());
        q.is_some_and(|q| q.written().contains_linked_hop())
    }
}

impl SnapshotExecutor {
    /// The states `candidates` leave in the branch at `captured_at`, the ones the
    /// query selects narrowed to what its result holds, or the result the query
    /// ends with when they cannot be captured whole. The Context Sources that did
    /// not answer for the entities a `q` hop links to are recorded in `shortfall`.
    ///
    /// # Errors
    ///
    /// Returns a transient store failure the deferred filters met reading the
    /// entities a `q` hop links to.
    pub(super) async fn captured_page(
        &self,
        mut candidates: Vec<CandidateEntity>,
        selection: &CaptureSelection<'_>,
        capture: &ForwardedCapture,
        captured_at: DateTime<Utc>,
        shortfall: &mut SourceShortfall,
    ) -> Result<PageOutcome<CapturedEntity>, SnapshotError> {
        remove_expired(&mut candidates, captured_at);
        let selected = match &selection.deferred {
            Some(deferred) => {
                let query = &self.sources.entity_query;
                match query
                    .answer_gathered(
                        &self.sources.live_target,
                        candidates,
                        deferred,
                        selection.list,
                        selection.context,
                        query.language_targeting(),
                    )
                    .await
                {
                    Ok(selected) => {
                        shortfall.record_unresolved(selected.failures());
                        selected.entities
                    }
                    Err(error) => return entity_query_failure(error).map(PageOutcome::Ended),
                }
            }
            None => selection.list.answered(candidates, captured_at),
        };
        Ok(match branch_states(selected, selection.dataset_ids, capture, captured_at) {
            Ok(entities) => PageOutcome::Entities(entities),
            Err(error) => PageOutcome::Ended(failure_detail(ExecutionFailure::UncapturableSourceEntity { cause: &error }.problem())),
        })
    }
}

/// Remove from every candidate the instances whose `expiresAt` passed at
/// `captured_at` (clause 4.22).
fn remove_expired(candidates: &mut [CandidateEntity], captured_at: DateTime<Utc>) {
    for candidate in candidates {
        candidate.state.remove_expired_instances(captured_at);
    }
}

/// What the branch holds of the `selected` candidates: each narrowed to the
/// instances `dataset_ids` selects, and one a source contributed to dated
/// `captured_at` where its holders left a time out.
///
/// # Errors
///
/// Returns [`AttributeNestingExceeded`] when a candidate a source contributed
/// to nests an attribute deeper than the branch could read back.
fn branch_states(
    selected: Vec<CandidateEntity>,
    dataset_ids: Option<&[DatasetSelector]>,
    capture: &ForwardedCapture,
    captured_at: DateTime<Utc>,
) -> Result<Vec<CapturedEntity>, AttributeNestingExceeded> {
    selected
        .into_iter()
        .map(|candidate| {
            let mut state = candidate.state;
            narrow_captured(&mut state, dataset_ids);
            let (state, undated) = match candidate.origin {
                StateOrigin::Stored => (state, None),
                StateOrigin::Received => (capture.written(state, captured_at)?, Some(SystemInstant::new(captured_at))),
            };
            Ok(CapturedEntity {
                state: Arc::new(state),
                times: AnsweredTimes {
                    entity: candidate.system_times,
                    undated,
                },
                replaces: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        captured_page::{CandidateEntity, CaptureSelection, StateOrigin, branch_states, remove_expired},
        forwarded_capture::ForwardedCapture,
    };
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::time::{date_time::NgsiLdDateTime, system_instant::SystemInstant};
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use andromeda_ngsi_ld_query::{dataset_selector::DatasetSelector, entity::compiled::CompiledEntityQuery, entity_selection::EntitySelection};
    use andromeda_ngsi_ld_representation::attribute_nesting::AttributeNestingLimit;
    use andromeda_ngsi_ld_request::deferred_split_filters::DeferredSplitFilters;
    use chrono::{DateTime, Utc};
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    const SPEED: &str = "https://example.org/speed";
    const BRAND: &str = "https://example.org/brand";

    fn property(value: i64, dataset_id: Option<&str>, expires_at: Option<&str>) -> Value {
        let mut instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": value}]
        });
        if let Some(dataset_id) = dataset_id {
            instance["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset_id}]);
        }
        if let Some(expires_at) = expires_at {
            instance["https://uri.etsi.org/ngsi-ld/expiresAt"] = json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires_at}]);
        }
        instance
    }

    fn candidate(speed: &[Value], brand: &[Value], origin: StateOrigin) -> CandidateEntity {
        let node = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.org/Vehicle"],
            SPEED: speed,
            BRAND: brand
        }]);
        CandidateEntity {
            state: EntityState::from_slice(node.to_string().as_bytes()).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            origin,
        }
    }

    /// The Vehicle as a source answers it once it kept no instance of it.
    fn bare() -> CandidateEntity {
        let node = json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.org/Vehicle"]}]);
        CandidateEntity {
            state: EntityState::from_slice(node.to_string().as_bytes()).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            origin: StateOrigin::Received,
        }
    }

    fn instant(text: &str) -> DateTime<Utc> {
        text.parse::<NgsiLdDateTime>().expect("an instant").get()
    }

    fn capture() -> ForwardedCapture {
        ForwardedCapture::new(AttributeNestingLimit::new(NonZeroUsize::new(4).expect("a positive limit")))
    }

    fn selection() -> Vec<DatasetSelector> {
        vec![DatasetSelector::Id("urn:ds:a".parse().expect("a dataset identifier"))]
    }

    /// The clause 4.8 times of every instance of `attribute`.
    fn stamps(state: &EntityState, attribute: &str) -> Vec<(Option<SystemInstant>, Option<SystemInstant>)> {
        state
            .attributes()
            .get(attribute)
            .map_or_default(|instances| instances.iter().map(|(_, instance)| (instance.created_at(), instance.modified_at())).collect())
    }

    /// Clause 4.22: an instance whose `expiresAt` passed before the capture is
    /// no part of the entity the query decides on, and an attribute left with
    /// none is gone.
    #[test]
    fn an_instance_expired_at_capture_time_is_removed_before_the_query_decides() {
        let mut candidates = [candidate(
            &[property(1, None, Some("2025-01-01T00:00:00Z"))],
            &[property(2, None, Some("2027-01-01T00:00:00Z"))],
            StateOrigin::Stored,
        )];
        remove_expired(&mut candidates, instant("2026-01-01T00:00:00Z"));
        assert!(!candidates[0].state.attributes().contains(SPEED));
        assert!(candidates[0].state.attributes().contains(BRAND));
    }

    /// Clause 5.7.2.4: a source told the Attribute list and the `datasetId`s
    /// answers an entity bare where it holds a listed attribute in another
    /// dataset, and the capture holds it. A source of a query with filters held
    /// back was told neither, so a bare entity has no listed attribute.
    #[test]
    fn a_bare_entity_of_a_source_told_the_whole_query_is_captured() {
        let compiled = CompiledEntityQuery::builder()
            .selection(EntitySelection::builder().attrs(vec![SPEED.parse().expect("a valid IRI")]).build())
            .build();
        let (named, context) = (selection(), ContextSpec::core_only());
        for (deferred, dataset_ids, captured) in [
            (None, Some(named.as_slice()), 1),
            (None, None, 0),
            (Some(DeferredSplitFilters::default()), Some(named.as_slice()), 0),
        ] {
            let selection = CaptureSelection::of(&compiled, deferred, dataset_ids, &context);
            pretty_assertions::assert_eq!(selection.list.answered(vec![bare()], Utc::now()).len(), captured, "{dataset_ids:?}");
        }
    }

    /// A local state no source contributed to keeps the times it was stored
    /// with, narrowed to the selected datasets.
    #[test]
    fn a_stored_candidate_is_narrowed_and_keeps_its_stored_times() {
        let mut stored = candidate(
            &[property(1, Some("urn:ds:a"), None), property(2, Some("urn:ds:b"), None)],
            &[property(3, Some("urn:ds:b"), None)],
            StateOrigin::Stored,
        );
        let stored_at: SystemInstant = "2020-01-01T00:00:00Z".parse().expect("RFC 3339");
        stored.state.stamp_attribute_instants(None, stored_at);
        let selection = selection();
        let states = branch_states(vec![stored], Some(&selection), &capture(), Utc::now()).expect("captures");
        pretty_assertions::assert_eq!(stamps(&states[0].state, SPEED), vec![(Some(stored_at), Some(stored_at))]);
        assert!(!states[0].state.attributes().contains(BRAND), "brand held only an unselected instance");
    }

    /// An entity a source contributed to is narrowed to the selected datasets
    /// and dated at the capture instant where it came without times.
    #[test]
    fn a_received_candidate_is_narrowed_and_dated_where_it_came_without_times() {
        let received = candidate(
            &[property(1, Some("urn:ds:a"), None), property(2, Some("urn:ds:b"), None)],
            &[property(3, Some("urn:ds:b"), None)],
            StateOrigin::Received,
        );
        let selection = selection();
        let captured_at = Utc::now();
        let states = branch_states(vec![received], Some(&selection), &capture(), captured_at).expect("captures");
        let at = Some(SystemInstant::new(captured_at));
        pretty_assertions::assert_eq!(stamps(&states[0].state, SPEED), vec![(at, at)]);
        assert!(!states[0].state.attributes().contains(BRAND), "brand held only an unselected instance");
    }
}
