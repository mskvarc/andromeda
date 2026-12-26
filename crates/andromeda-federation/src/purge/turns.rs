//! The order the purges of one client request are sent in (clause 5.6.21.4).
//!
//! The clause selects the entities first and deletes after that. A source selects again
//! for each purge it gets, so one that deletes an attribute the client's filters read can
//! hide its entities from the purges after it. Such a purge therefore goes last, and only
//! once nothing of the same entities is left of an earlier one that it doesn't delete itself:
//! were it sent after a failure, whole or in part, a repeat of the request could find nothing
//! and answer that everything is purged. Those that go last hide nothing from each other.

use crate::{
    FederationService,
    forwarded_query::purge_selection::PurgeSelection,
    forwarded_write::PlannedWrite,
    outcome::{ForwardedWriteOutcome, ForwardedWriteResult, TransportFailure},
    provision_purge::ForwardedPurgeResult,
    source_key::SourceKey,
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use futures::StreamExt;
use std::collections::HashSet;

/// When a purge is sent, beside the others of one client request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PurgeTurn {
    /// Whatever it deletes leaves the filters what they read.
    First,
    /// Once every purge of the first turn is answered.
    Last,
}

/// Where one purge goes and what it names there.
pub(crate) struct PurgeTarget<'a> {
    /// The source.
    pub(crate) source: SourceKey<'a>,
    /// The registrations it carries out a part of.
    pub(crate) registrations: Vec<&'a Identifier>,
    /// What it names, `None` where the purges of the registration couldn't be written, so
    /// that nothing is known of them.
    pub(crate) names: Option<Vec<PurgeSelection>>,
}

impl PurgeTarget<'_> {
    /// Whether this purge has to wait for `other`, which is incomplete: once it is through,
    /// the filters no longer find an entity of which something may be left.
    fn waits_for(&self, other: &PurgeTarget<'_>) -> bool {
        self.leaves_to(other, PurgeSelection::may_share_an_entity_with)
    }

    /// Whether `other` may delete something of the entity `id` that this purge doesn't.
    fn leaves_more_to(&self, other: &PurgeTarget<'_>, id: &Identifier) -> bool {
        self.leaves_to(other, |_, other| other.may_name(id))
    }

    /// Whether `other` may delete something at the same source that this purge doesn't, of
    /// an entity `shared` finds both to name.
    ///
    /// What two purges delete is compared only where this one carries out a part of every
    /// registration of `other`: those of others can be for the instances of other
    /// `datasetId`s.
    fn leaves_to(&self, other: &PurgeTarget<'_>, shared: impl Fn(&PurgeSelection, &PurgeSelection) -> bool) -> bool {
        if self.source != other.source {
            return false;
        }
        let Some(own) = &self.names else {
            return true;
        };
        let is_comparable = other.registrations.iter().all(|registration| self.registrations.contains(registration));
        let mut own = own.iter().filter(|own| !own.takes_entities());
        own.any(|own| {
            let leaves = |other: &PurgeSelection| shared(own, other) && !(is_comparable && own.deletes_all_of(other));
            other.names.as_ref().is_none_or(|others| others.iter().any(leaves))
        })
    }
}

/// Whom a failure of a purge is reported against, under one of its registrations.
pub(crate) struct PurgeReport<'a> {
    /// The registration.
    pub(crate) registration: &'a ContextSourceRegistration,
    /// The entities.
    pub(crate) ids: Vec<Identifier>,
}

impl PurgeReport<'_> {
    /// That the purge came to `outcome`.
    pub(crate) fn of(self, outcome: ForwardedWriteOutcome) -> ForwardedPurgeResult {
        ForwardedPurgeResult {
            result: ForwardedWriteResult {
                mode: self.registration.access.mode.unwrap_or_default(),
                registration_id: self.registration.id.clone(), // clone: the result outlives the registrations that were read
                outcome,
                attributes: Vec::new(),
            },
            reported_ids: self.ids,
        }
    }
}

/// One purge that is due.
pub(crate) struct DuePurge<'a> {
    /// Where it goes.
    pub(crate) target: PurgeTarget<'a>,
    /// The request.
    pub(crate) write: PlannedWrite<'a>,
    /// Whom a failure of it is reported against, under each of its registrations.
    pub(crate) reports: Vec<PurgeReport<'a>>,
}

/// What one purge came to, for each of its registrations.
struct PurgeResults<'a> {
    /// Where it went, or was to go.
    target: PurgeTarget<'a>,
    /// What it came to under each of its registrations.
    results: Vec<ForwardedPurgeResult>,
}

impl<'a> PurgeResults<'a> {
    /// That the purge of `target`, reported by `reports`, came to `outcome`.
    fn of(target: PurgeTarget<'a>, reports: Vec<PurgeReport<'a>>, outcome: &ForwardedWriteOutcome) -> PurgeResults<'a> {
        // clone: every registration reports what the one request came to
        let results = reports.into_iter().map(|report| report.of(outcome.clone())).collect();
        PurgeResults { target, results }
    }

    /// Whether something the purge asked for is left at the source.
    fn is_incomplete(&self) -> bool {
        self.results.iter().any(ForwardedPurgeResult::is_incomplete)
    }

    /// What the purge came to where it failed as a whole.
    fn failure(&self) -> Option<&ForwardedWriteOutcome> {
        let mut failures = self.results.iter().map(|sent| &sent.result).filter(|result| result.is_failure());
        failures.next().map(|result| &result.outcome)
    }
}

/// The purges of one client request, by their turn.
#[derive(Default)]
pub(crate) struct PurgeTurns<'a> {
    /// Those that are not sent, because of what the source or its registration came to
    /// before, each with that as its result.
    refused: Vec<PurgeResults<'a>>,
    /// Those that are never sent, because of what their registrations say. No repeat of the
    /// request changes that, so no other purge waits for them.
    unsupported: Vec<PurgeResults<'a>>,
    /// Those of the first turn.
    first: Vec<DuePurge<'a>>,
    /// Those of the last.
    last: Vec<DuePurge<'a>>,
}

impl<'a> PurgeTurns<'a> {
    /// Add the purge of `target` that is not sent, because of `outcome`.
    pub(crate) fn refuse(&mut self, target: PurgeTarget<'a>, reports: Vec<PurgeReport<'a>>, outcome: &ForwardedWriteOutcome) {
        let is_unsupported = matches!(outcome, ForwardedWriteOutcome::NotAdvertised | ForwardedWriteOutcome::PurgeNotSupported(_));
        let refused = if is_unsupported { &mut self.unsupported } else { &mut self.refused };
        refused.push(PurgeResults::of(target, reports, outcome));
    }

    /// Add `purge` to those of `turn`.
    pub(crate) fn push(&mut self, turn: PurgeTurn, purge: DuePurge<'a>) {
        match turn {
            PurgeTurn::First => self.first.push(purge),
            PurgeTurn::Last => self.last.push(purge),
        }
    }
}

impl FederationService {
    /// Send every purge of `turns` in its turn. One of the last turn is not sent when an
    /// earlier one it [waits for](PurgeTarget::waits_for) is incomplete, and has failed then
    /// as that one did, or because that one was completed in part.
    ///
    /// An entity a source purged is left out of what it reports where another purge left
    /// something of it there. What a purge that was sent came to stands before what kept
    /// others of its registration from being sent.
    pub(crate) async fn purge_in_turns(&self, turns: PurgeTurns<'_>) -> Vec<ForwardedPurgeResult> {
        let first = self.purge_at_once(turns.first).await;
        let mut held_back = Vec::new();
        let mut due = Vec::new();
        for purge in turns.last {
            let mut earlier = first.iter().chain(&turns.refused);
            let Some(incomplete) = earlier.find(|sent| sent.is_incomplete() && purge.target.waits_for(&sent.target)) else {
                due.push(purge);
                continue;
            };
            let in_part = ForwardedWriteOutcome::Transport(TransportFailure::HeldBack);
            held_back.push(PurgeResults::of(purge.target, purge.reports, incomplete.failure().unwrap_or(&in_part)));
        }
        let mut results = first;
        results.extend(self.purge_at_once(due).await);
        results.extend(held_back);
        results.extend(turns.refused);
        results.extend(turns.unsupported);
        withhold_unfinished(&mut results);
        results.into_iter().flat_map(|sent| sent.results).collect()
    }

    /// Send `purges`, at most `csr_concurrency` at a time.
    async fn purge_at_once<'a>(&self, purges: Vec<DuePurge<'a>>) -> Vec<PurgeResults<'a>> {
        fan_out_unordered(purges, self.csr_concurrency.get(), |DuePurge { target, write, reports }| async move {
            let result = self.execute_write(write).await;
            PurgeResults::of(target, reports, &result.outcome)
        })
        .collect()
        .await
    }
}

/// Take out of what each source reports as purged the entities another purge of `results`
/// left something of there (Table 5.2.16-1).
fn withhold_unfinished(results: &mut [PurgeResults<'_>]) {
    let is_left = |target: &PurgeTarget<'_>, id: &Identifier| {
        let mut others = results.iter().filter(|other| other.is_incomplete() && target.leaves_more_to(&other.target, id));
        others.any(|other| other.results.iter().any(|sent| sent.has_left(id)))
    };
    let unfinished: Vec<HashSet<Identifier>> = results
        .iter()
        .map(|sent| {
            // Every registration of a purge reports the one answer of its source.
            let answer = sent.results.iter().find_map(ForwardedPurgeResult::batch_result);
            let purged = answer.map_or(&[][..], |result| result.success.as_slice());
            purged.iter().filter(|id| is_left(&sent.target, id)).cloned().collect() // clone: the results are written once every one is read
        })
        .collect();
    for (sent, unfinished) in results.iter_mut().zip(unfinished) {
        for result in &mut sent.results {
            result.withhold(&unfinished);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{forwarded_query::purge_selection::PurgeSelection, purge::turns::PurgeTarget, source_key::SourceKey};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use sonic_rs::json;

    /// What two purges delete can be compared only where one covers every registration of the
    /// other: that of another may be for the instances of other `datasetId`s.
    #[test]
    fn a_purge_waits_for_one_that_may_delete_something_else() {
        let registration: ContextSourceRegistration = sonic_rs::from_value(&json!({
            "id": "urn:r:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration");
        let [one, other]: [Identifier; 2] = ["urn:r:1", "urn:r:2"].map(|id| id.parse().expect("a valid identifier"));
        let target = |registrations: Vec<_>, names: Option<&[&str]>| PurgeTarget {
            source: SourceKey::of(&registration),
            registrations,
            names: names.map(|names| vec![PurgeSelection::dropping(names)]),
        };
        let both = Some(&["speed", "brand"][..]);
        for (registrations, incomplete, waits) in [
            (vec![&one], target(vec![&one], Some(&["brand"])), false),
            (vec![&one], target(vec![&one], Some(&["owner"])), true),
            (vec![&one], target(vec![&one, &other], Some(&["brand"])), true),
            (vec![&one, &other], target(vec![&other], Some(&["brand"])), false),
            (vec![&one], target(vec![&other], Some(&["brand"])), true),
            (vec![&one], target(vec![&one], None), true),
        ] {
            assert_eq!(target(registrations, both).waits_for(&incomplete), waits, "{:?}", incomplete.registrations);
        }
    }
}
