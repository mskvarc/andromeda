//! How far the capture of one snapshot temporal query is, across its passes
//! over the Context Sources (clauses 5.7.4.4 and 5.16.1.4).

use crate::executor::{
    captured_pass::CapturePass,
    earlier_observations::EarlierObservations,
    held_scopes::HeldScopes,
    instance_walk::{InstanceWalk, WalkProgress, WalkRefusal},
    merged_last_n::MergedLastN,
    settled_stretch::SettledStretch,
    source_parts::SourceParts,
    source_pass::SourcePass,
    stored_versions::StoredVersions,
    temporal_page_capture::CapturePage,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::window::TemporalWindow;
use andromeda_temporal::service::TemporalRange;
use std::{collections::HashSet, num::NonZeroU32};

/// What a capture stored of its query's result, and what a later page or pass
/// is still to store.
#[derive(Default)]
pub(super) struct CaptureProgress {
    /// Every entity a page stored.
    pub(super) captured: HashSet<Identifier>,
    /// What the sources answered and no page stored yet.
    pub(super) parts: SourceParts,
    /// The latest listed instances the sources were asked for beside the query,
    /// for its `attrs` to select the entities by. They are no part of an entity
    /// a page stored.
    pub(super) selecting: SourceParts,
    /// The merged entities held to the query's `lastN`; `None` for a query
    /// without one, and for one no source contributed an entity to, whose
    /// entities this broker's own read holds to it.
    pub(super) last_n: Option<MergedLastN>,
    /// The versions stored of the instances a later page may hold in another one.
    pub(super) versions: StoredVersions,
    /// The latest `observedAt` earlier passes stored, for a query whose passes
    /// don't follow it; `None` for every other.
    pub(super) earlier: Option<EarlierObservations>,
    /// The Scopes of the entities met, where the capture stores its window in
    /// stretches; `None` where one page holds every part of an entity whole.
    pub(super) scopes: Option<HeldScopes>,
    /// The local entities the query was admitted with, where a later pass is
    /// held to the entity limit with them.
    pub(super) admitted: Vec<Identifier>,
    /// The pages of entities whose part held here reaches past what the last
    /// pass settled, each as far as it is read.
    pub(super) read_on: Vec<CapturePage>,
}

/// Where the rest of the part held here of a page's entities is, once a page of
/// their instances is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalRest {
    /// On the next page of instances, which this pass reads.
    NextPage,
    /// Past what this pass settles, where a later one reads on.
    LaterPass,
    /// Nowhere: all of it is taken.
    Taken,
}

/// One page of the instances held here, as far as a pass settles them.
pub(super) struct SettledHere {
    /// The instances to store.
    pub(super) histories: Vec<TemporalHistory>,
    /// The stretch the page settles of every holder's part.
    pub(super) settled: SettledStretch,
    /// Where the rest of the part held here is.
    pub(super) rest: LocalRest,
}

impl SettledHere {
    /// The page of entities this broker holds nothing of, in a pass that settles
    /// `settled`.
    pub(super) const fn none(settled: SettledStretch) -> SettledHere {
        SettledHere {
            histories: Vec::new(),
            settled,
            rest: LocalRest::Taken,
        }
    }
}

impl CaptureProgress {
    /// The entities met so far, those `pass` answers among them.
    pub(super) fn met_with<'p>(&'p self, pass: &'p SourcePass) -> HashSet<&'p Identifier> {
        let mut entities = pass.identifiers();
        let waiting = self.parts.entities().chain(self.selecting.entities()).chain(&self.admitted);
        let scoped = self.scopes.iter().flat_map(HeldScopes::entities);
        entities.extend(self.captured.iter().chain(waiting).chain(scoped));
        entities
    }

    /// Take up a capture of `window` whose first pass settles `settled` of it,
    /// `last_n` being the query's where a source contributed to its result.
    ///
    /// The entities are stored in stretches where the sources stopped short, and
    /// under `lastN` where the part held here of one takes several pages.
    pub(super) fn begin(&mut self, window: TemporalWindow, last_n: Option<NonZeroU32>, settled: SettledStretch) {
        self.last_n = last_n.map(|last_n| MergedLastN::new(last_n, window.timeproperty));
        self.scopes = (last_n.is_some() || !settled.is_whole()).then(|| HeldScopes::new(window));
        let follows_observations = last_n.is_some() || window.timeproperty == TimeProp::Observed;
        self.earlier = (!settled.is_whole() && !follows_observations).then(EarlierObservations::default);
    }

    /// Gather what the sources answered in `pass`, their Scopes apart where the
    /// capture stores its window in stretches.
    pub(super) fn gather(&mut self, pass: SourcePass) {
        let mut answers = pass.into_answers();
        if let Some(scopes) = &mut self.scopes {
            scopes.take_answered(&mut answers);
        }
        self.parts.gather(answers);
    }

    /// What `pass` stores of `histories`, the page of instances `walk` is at,
    /// answered with `range`. The walk goes on to the next page unless the pass
    /// ends in this one.
    ///
    /// # Errors
    ///
    /// Returns [`WalkRefusal`] when the rest of a partial page cannot be read.
    pub(super) fn settle_here(
        &mut self,
        walk: &mut InstanceWalk,
        pass: CapturePass<'_>,
        mut histories: Vec<TemporalHistory>,
        range: Option<&TemporalRange>,
    ) -> Result<SettledHere, WalkRefusal> {
        walk.trim(&mut histories);
        if let Some(scopes) = &mut self.scopes {
            scopes.take_held_here(&mut histories);
        }
        let cut = walk.cut_of(range)?;
        let rest = if pass.settled.is_covered_to(cut) {
            if cut.is_some() || pass.settled.leaves_some_of(&histories) {
                LocalRest::LaterPass
            } else {
                LocalRest::Taken
            }
        } else {
            match walk.advance(cut)? {
                WalkProgress::Resumed => LocalRest::NextPage,
                WalkProgress::Complete => LocalRest::Taken,
            }
        };
        let settled = match (&self.last_n, rest) {
            (Some(_), LocalRest::NextPage) => pass.settled.no_older_than(cut),
            (Some(_), LocalRest::LaterPass | LocalRest::Taken) | (None, LocalRest::NextPage | LocalRest::LaterPass | LocalRest::Taken) => pass.settled,
        };
        // Where the window is not stored in stretches, all that is read is
        // stored as it is read.
        if self.scopes.is_some() || !settled.is_whole() {
            settled.keep_in(pass.interval, &mut histories);
        }
        // The walk holds the broker's own instances alone to `lastN`: the
        // source walk held what each source answered to it, unless the filters
        // of a split query are applied to it first.
        walk.keep_lacking(&mut histories);
        Ok(SettledHere { histories, settled, rest })
    }
}

#[cfg(test)]
mod tests;
