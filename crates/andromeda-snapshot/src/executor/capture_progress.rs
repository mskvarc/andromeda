//! How far the capture of one snapshot temporal query is, across its passes
//! over the Context Sources (clauses 5.7.4.4 and 5.16.1.4).

use crate::executor::{
    captured_pass::CapturePass,
    earlier_observations::EarlierObservations,
    held_scopes::{HeldScopes, ScopeKeeping},
    instance_walk::{InstanceWalk, WalkProgress, WalkRefusal},
    merged_last_n::MergedLastN,
    merged_page::OtherPages,
    settled_stretch::SettledStretch,
    source_parts::SourceParts,
    source_pass::SourcePass,
    stored_entities::StoredEntities,
    stored_versions::{LaterVersions, StoredVersions},
    temporal_page_capture::CapturePage,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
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
    /// The entities stored whose pages are not all stored yet.
    pub(super) entities: StoredEntities,
    /// The versions stored of the instances a later page may hold in another one.
    pub(super) versions: StoredVersions,
    /// The latest `observedAt` earlier passes stored, for a query whose passes
    /// don't follow it; `None` for every other.
    pub(super) earlier: Option<EarlierObservations>,
    /// The Scopes of the entities met.
    pub(super) scopes: ScopeKeeping,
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

/// What the sources answered of a page's entities, as the pages of the instances
/// held here of them have to know it.
pub(super) struct AnsweredOfPage {
    /// The entities.
    entities: HashSet<Identifier>,
    /// The `instanceId`s, where the order of the pages doesn't tell which of two
    /// versions is the current one.
    instances: HashSet<Identifier>,
}

impl AnsweredOfPage {
    /// What `parts` holds of the entities `entity_ids` in `pass`.
    pub(super) fn of(parts: &SourceParts, entity_ids: &[Identifier], pass: CapturePass<'_>) -> AnsweredOfPage {
        let answered = || parts.of(entity_ids);
        let ordered = pass.params.last_n.is_some() || pass.follows_observations();
        let documents = answered().filter(|_| !ordered).filter_map(TemporalHistory::instances);
        AnsweredOfPage {
            // clone: the identifiers outlive the parts, which the pages take
            entities: answered().filter_map(TemporalHistory::id).cloned().collect(),
            instances: documents
                .flat_map(TemporalDocument::instances)
                .filter_map(|(_, instance)| instance.instance_id())
                .cloned()
                .collect(),
        }
    }
}

impl CaptureProgress {
    /// The entities met so far, those `pass` answers among them.
    pub(super) fn met_with<'p>(&'p self, pass: &'p SourcePass) -> HashSet<&'p Identifier> {
        let mut entities = pass.identifiers();
        let waiting = self.parts.entities().chain(self.selecting.entities()).chain(&self.admitted);
        entities.extend(self.captured.iter().chain(waiting).chain(self.scopes.entities()));
        entities
    }

    /// Take up a capture of `window` whose first pass settles `settled` of it,
    /// `last_n` being the query's where a source contributed to its result.
    ///
    /// The entities are stored in stretches where the sources stopped short, and
    /// under `lastN` where the part held here of one takes several pages.
    pub(super) fn begin(&mut self, window: TemporalWindow, last_n: Option<NonZeroU32>, settled: SettledStretch) {
        self.last_n = last_n.map(|last_n| MergedLastN::new(last_n, window.timeproperty));
        if last_n.is_some() || !settled.is_whole() {
            self.scopes = ScopeKeeping::ApartForCapture(HeldScopes::new(window));
        }
        let follows_observations = last_n.is_some() || window.timeproperty == TimeProp::Observed;
        self.earlier = (!settled.is_whole() && !follows_observations).then(EarlierObservations::default);
    }

    /// Gather what the sources answered in `pass`, their Scopes apart where the
    /// capture stores its window in stretches.
    pub(super) fn gather(&mut self, pass: SourcePass) {
        let mut answers = pass.into_answers();
        if let Some(scopes) = self.scopes.apart() {
            scopes.take_answered(&mut answers);
        }
        self.parts.gather(answers);
    }

    /// What `pass` stores of `histories`, the page `walk` is at of the instances
    /// held here of `entity_ids`, answered with `range`. The walk goes on to the
    /// next page unless the pass ends in this one.
    ///
    /// Where a source has a part of the entities too, the page settles every part
    /// as far as it was read itself, so that what the holders have of one
    /// instant is stored together.
    ///
    /// # Errors
    ///
    /// Returns [`WalkRefusal`] when the rest of a partial page cannot be read.
    pub(super) fn settle_here(
        &mut self,
        walk: &mut InstanceWalk,
        pass: CapturePass<'_>,
        entity_ids: &[Identifier],
        mut histories: Vec<TemporalHistory>,
        range: Option<&TemporalRange>,
    ) -> Result<SettledHere, WalkRefusal> {
        walk.trim(&mut histories);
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
        let answered = self.parts.of(entity_ids).next().is_some();
        let settled = match rest {
            LocalRest::NextPage if answered || self.last_n.is_some() => pass.settled.as_far_as(walk.direction(), cut),
            LocalRest::NextPage | LocalRest::LaterPass | LocalRest::Taken => pass.settled,
        };
        if answered && rest == LocalRest::NextPage && self.scopes.apart().is_none() {
            let window = TemporalWindow::builder()
                .interval(pass.interval)
                .timeproperty(pass.params.timeproperty_or_default())
                .build();
            let mut scopes = HeldScopes::new(window);
            self.parts.hold_scopes(entity_ids, &mut scopes);
            self.scopes = ScopeKeeping::ApartForPage(scopes);
        }
        let scopes = self.scopes.apart();
        // Where the window is not stored in stretches, all that is read is
        // stored as it is read.
        let in_stretches = scopes.is_some() || !settled.is_whole();
        if let Some(scopes) = scopes {
            scopes.take_held_here(&mut histories);
        }
        if in_stretches {
            settled.keep_in(pass.interval, &mut histories);
        }
        // The walk holds the broker's own instances alone to `lastN`: the
        // source walk held what each source answered to it, unless the filters
        // of a split query are applied to it first.
        walk.keep_lacking(&mut histories);
        Ok(SettledHere { histories, settled, rest })
    }

    /// What the page of `pass` whose entities the sources answered `answered` of
    /// has to know of the other pages, `rest` being where the rest of the part
    /// held here is.
    pub(super) const fn others<'p>(&'p mut self, pass: CapturePass<'_>, answered: &'p AnsweredOfPage, rest: LocalRest) -> OtherPages<'p> {
        let later = match (&self.last_n, rest) {
            (Some(_), _) if !pass.settled.is_whole() => LaterVersions::Everything,
            (Some(_), LocalRest::NextPage) => LaterVersions::Entities(&answered.entities),
            (None, LocalRest::NextPage) => LaterVersions::Instances(&answered.instances),
            (Some(_) | None, LocalRest::LaterPass | LocalRest::Taken) => LaterVersions::Nothing,
        };
        OtherPages {
            last_n: self.last_n.as_mut(),
            entities: &mut self.entities,
            versions: &mut self.versions,
            later,
        }
    }

    /// Forget what the pages of `pass` remembered of `entity_ids`, the last of
    /// which is stored, unless a later pass may bring more of them under
    /// `lastN`.
    pub(super) fn forget_pages(&mut self, pass: CapturePass<'_>, entity_ids: &[Identifier]) {
        if self.last_n.is_none() || pass.settled.is_whole() {
            self.entities.forget(entity_ids);
            self.versions.forget(entity_ids);
        }
    }
}

#[cfg(test)]
mod tests;
