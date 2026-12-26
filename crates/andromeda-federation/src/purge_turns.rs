//! The order the purges of one client request are sent in (clause 5.6.21.4).
//!
//! The clause selects the entities first and deletes after that. A source selects again
//! for each purge it gets, so one that deletes an attribute the client's filters read
//! hides its entities from the purges after it. Such a purge therefore goes last, and
//! only once nothing of the same entities is left that it doesn't delete itself: were it
//! sent after a failure, whole or in part, a repeat of the request would find nothing and
//! answer that everything is purged.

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

/// What a purge names at its source.
pub(crate) enum PurgedThere {
    /// The purges of a registration couldn't be written, so nothing is known of them.
    Unknown,
    /// These entities.
    Named(Vec<PurgeSelection>),
    /// What the source may hold beside the entities it named, as it warned.
    LeftOut(Vec<PurgeSelection>),
}

/// Where one purge goes and what it names there.
pub(crate) struct PurgeTarget<'a> {
    /// The source.
    pub(crate) source: SourceKey<'a>,
    /// The registration it goes under.
    pub(crate) registration: &'a Identifier,
    /// What it names.
    pub(crate) names: PurgedThere,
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
    /// What two registrations have a purge delete isn't compared: each has `datasetId`s and
    /// a spelling of the names of its own.
    fn leaves_to(&self, other: &PurgeTarget<'_>, shared: impl Fn(&PurgeSelection, &PurgeSelection) -> bool) -> bool {
        let is_same_registration = self.registration == other.registration;
        let leaves = |own: &PurgeSelection| {
            !own.takes_entities()
                && match &other.names {
                    PurgedThere::Unknown => true,
                    PurgedThere::Named(others) => others
                        .iter()
                        .any(|other| shared(own, other) && !(is_same_registration && own.deletes_all_of(other))),
                    PurgedThere::LeftOut(others) => others
                        .iter()
                        .any(|other| shared(own, other) && !(is_same_registration && own.makes_up_for(other))),
                }
        };
        self.source == other.source
            && match &self.names {
                PurgedThere::Unknown => true,
                PurgedThere::Named(own) | PurgedThere::LeftOut(own) => own.iter().any(leaves),
            }
    }
}

/// One purge that is due.
pub(crate) struct DuePurge<'a> {
    /// Where it goes.
    pub(crate) target: PurgeTarget<'a>,
    /// The request.
    pub(crate) write: PlannedWrite<'a>,
    /// The entities a failure of it is reported against.
    pub(crate) reported_ids: Vec<Identifier>,
}

impl<'a> DuePurge<'a> {
    /// This purge not sent, because `outcome` is what an earlier one came to at its
    /// source.
    fn held_back(self, outcome: ForwardedWriteOutcome) -> (PurgeTarget<'a>, ForwardedPurgeResult) {
        let registration = self.write.registration;
        let result = ForwardedPurgeResult {
            result: ForwardedWriteResult {
                mode: registration.access.mode.unwrap_or_default(),
                registration_id: registration.id,
                outcome,
                attributes: Vec::new(),
            },
            reported_ids: self.reported_ids,
        };
        (self.target, result)
    }
}

/// The purges of one client request, by their turn.
#[derive(Default)]
pub(crate) struct PurgeTurns<'a> {
    /// Those that are not sent, because of what the source or its registration came to
    /// before, each with that as its result.
    refused: Vec<(PurgeTarget<'a>, ForwardedPurgeResult)>,
    /// Those that are never sent, because their registration doesn't offer what they take.
    not_offered: Vec<(PurgeTarget<'a>, ForwardedPurgeResult)>,
    /// Those of the first turn.
    first: Vec<DuePurge<'a>>,
    /// Those of the last.
    last: Vec<DuePurge<'a>>,
}

impl<'a> PurgeTurns<'a> {
    /// Add the purge of `target` that is not sent and comes to `result`.
    pub(crate) fn refuse(&mut self, target: PurgeTarget<'a>, result: ForwardedPurgeResult) {
        self.refused.push((target, result));
    }

    /// Add the purge of `target` that its registration doesn't offer, or not in the way it
    /// is needed, which comes to `result`. Every repeat of the request is told the same,
    /// whatever the source holds then, so no other purge waits for it.
    pub(crate) fn decline(&mut self, target: PurgeTarget<'a>, result: ForwardedPurgeResult) {
        self.not_offered.push((target, result));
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
            match earlier.find(|(target, sent)| sent.is_incomplete() && purge.target.waits_for(target)) {
                Some((_, sent)) if sent.result.is_failure() => held_back.push(purge.held_back(sent.result.outcome.clone())), // clone: both purges report the failure
                Some(_) => held_back.push(purge.held_back(ForwardedWriteOutcome::Transport(TransportFailure::HeldBack))),
                None => due.push(purge),
            }
        }
        let mut results = first;
        results.extend(self.purge_at_once(due).await);
        results.extend(held_back);
        results.extend(turns.refused);
        results.extend(turns.not_offered);
        withhold_unfinished(&mut results);
        results.into_iter().map(|(_, sent)| sent).collect()
    }

    /// Send `purges`, at most `csr_concurrency` at a time.
    async fn purge_at_once<'a>(&self, purges: Vec<DuePurge<'a>>) -> Vec<(PurgeTarget<'a>, ForwardedPurgeResult)> {
        fan_out_unordered(purges, self.csr_concurrency.get(), |DuePurge { target, write, reported_ids }| async move {
            let result = self.execute_write(write).await;
            (target, ForwardedPurgeResult { result, reported_ids })
        })
        .collect()
        .await
    }
}

/// Take out of what each source reports as purged the entities another purge of `results`
/// left something of there (Table 5.2.16-1).
fn withhold_unfinished(results: &mut [(PurgeTarget<'_>, ForwardedPurgeResult)]) {
    let is_left = |target: &PurgeTarget<'_>, id: &Identifier| {
        let mut others = results.iter().filter(|(other, sent)| sent.is_incomplete() && target.leaves_more_to(other, id));
        others.any(|(_, sent)| sent.has_left(id))
    };
    let unfinished: Vec<HashSet<Identifier>> = results
        .iter()
        .map(|(target, sent)| {
            let purged = sent.batch_result().map_or(&[][..], |result| result.success.as_slice());
            purged.iter().filter(|id| is_left(target, id)).cloned().collect() // clone: the results are written once every one is read
        })
        .collect();
    for ((_, sent), unfinished) in results.iter_mut().zip(unfinished) {
        sent.withhold(&unfinished);
    }
}
