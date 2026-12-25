//! The order the purges of one client request are sent in (clause 5.6.21.4).
//!
//! The clause selects the entities first and deletes after that. A source selects again
//! for each purge it gets, so one that deletes an attribute the client's filters read
//! hides its entities from the purges after it. Such a purge therefore goes last, and
//! only once the source has done what came before for the same entities: were it sent
//! after a failure, a repeat of the request would find nothing and answer that everything
//! is purged.

use crate::{
    FederationService,
    forwarded_query::purge_selection::PurgeSelection,
    forwarded_write::PlannedWrite,
    outcome::{ForwardedWriteOutcome, ForwardedWriteResult},
    provision_purge::ForwardedPurgeResult,
    source_key::SourceKey,
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::StreamExt;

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

impl DuePurge<'_> {
    /// This purge not sent, because `outcome` is what an earlier one came to at its
    /// source.
    fn held_back(self, outcome: ForwardedWriteOutcome) -> ForwardedPurgeResult {
        let registration = self.write.registration;
        ForwardedPurgeResult {
            result: ForwardedWriteResult {
                mode: registration.access.mode.unwrap_or_default(),
                registration_id: registration.id,
                outcome,
                attributes: Vec::new(),
            },
            reported_ids: self.reported_ids,
        }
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
    /// of the first failed that may name an entity of its own at the same source, and has
    /// failed as that one did.
    pub(crate) async fn purge_in_turns(&self, turns: PurgeTurns<'_>) -> Vec<ForwardedPurgeResult> {
        let first = self.purge_at_once(turns.first).await;
        let mut results = Vec::new();
        let mut due = Vec::new();
        for purge in turns.last {
            let mut failed = first.iter().filter(|(_, sent)| sent.result.is_failure());
            match failed.find(|(target, _)| target.may_share_an_entity_with(&purge.target)) {
                Some((_, sent)) => results.push(purge.held_back(sent.result.outcome.clone())), // clone: both purges report the failure
                None => due.push(purge),
            }
        }
        results.extend(first.into_iter().map(|(_, sent)| sent));
        results.extend(self.purge_at_once(due).await.into_iter().map(|(_, sent)| sent));
        results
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
