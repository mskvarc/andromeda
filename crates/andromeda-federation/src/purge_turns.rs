//! The order the purges of one client request are sent in (clause 5.6.21.4).
//!
//! The clause selects the entities first and deletes after that. A source selects again
//! for each purge it gets, so one that deletes an attribute the client's filters read
//! hides its entities from the purges after it. Such a purge therefore goes last, and
//! only once the source has done what came before for the same entities: were it sent
//! after a failure, whole or in part, a repeat of the request would find nothing and answer
//! that everything is purged.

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

/// Where one purge goes and what it names there.
pub(crate) struct PurgeTarget<'a> {
    /// The source.
    pub(crate) source: SourceKey<'a>,
    /// What it names, `None` where the purges of a registration couldn't be written.
    pub(crate) selection: Option<PurgeSelection>,
}

impl PurgeTarget<'_> {
    /// Whether an entity of one source may be named here and by `other`.
    fn may_share_an_entity_with(&self, other: &PurgeTarget<'_>) -> bool {
        let may_share = |selection: &PurgeSelection| other.selection.as_ref().is_none_or(|other| selection.may_share_an_entity_with(other));
        self.source == other.source && self.selection.as_ref().is_none_or(may_share)
    }

    /// Whether `other` deletes something of the entity `id` that this purge doesn't.
    fn leaves_more_to(&self, other: &PurgeTarget<'_>, id: &Identifier) -> bool {
        let deletes_more = |selection: &PurgeSelection| other.selection.as_ref().is_none_or(|other| selection.leaves_more_to(other, id));
        self.source == other.source && self.selection.as_ref().is_none_or(deletes_more)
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
    /// Those of the first turn.
    first: Vec<DuePurge<'a>>,
    /// Those of the last.
    last: Vec<DuePurge<'a>>,
}

impl<'a> PurgeTurns<'a> {
    /// Add `purge` to those of `turn`.
    pub(crate) fn push(&mut self, turn: PurgeTurn, purge: DuePurge<'a>) {
        match turn {
            PurgeTurn::First => self.first.push(purge),
            PurgeTurn::Last => self.last.push(purge),
        }
    }
}

impl FederationService {
    /// Send every purge of `turns` in its turn. One of the last turn is not sent when one
    /// of the first is incomplete that may name an entity of its own at the same source, and
    /// has failed as that one did, or because that one was completed in part.
    ///
    /// An entity a source purged is left out of what it reports where another purge left
    /// something of it there.
    pub(crate) async fn purge_in_turns(&self, turns: PurgeTurns<'_>) -> Vec<ForwardedPurgeResult> {
        let first = self.purge_at_once(turns.first).await;
        let mut held_back = Vec::new();
        let mut due = Vec::new();
        for purge in turns.last {
            let mut incomplete = first.iter().filter(|(_, sent)| sent.is_incomplete());
            match incomplete.find(|(target, _)| target.may_share_an_entity_with(&purge.target)) {
                Some((_, sent)) if sent.result.is_failure() => held_back.push(purge.held_back(sent.result.outcome.clone())), // clone: both purges report the failure
                Some(_) => held_back.push(purge.held_back(ForwardedWriteOutcome::Transport(TransportFailure::HeldBack))),
                None => due.push(purge),
            }
        }
        let mut results = first;
        results.extend(held_back);
        results.extend(self.purge_at_once(due).await);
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
