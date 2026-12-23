//! Settling a page of a temporal capture with what the Snapshot's branch holds of
//! its entities (clauses 4.5.5.3, 4.5.7, 5.7.4.4 and 5.16.1.4).
//!
//! The merge settles what the holders have of one page. One instance can come on
//! two pages all the same: two versions of it stand at different instants, two
//! holders recorded it at different times, or two queries of the Snapshot both
//! retrieve it. The branch keeps the instants each instance was retrieved with, so
//! the later page is settled with the instances stored before it by the rule of
//! the merge, and nothing of the history is held in memory for it.
//!
//! The branch is asked for no more than can be there. An entity it holds nothing of
//! has nothing to settle, and one no source answered a part of has one version of
//! each instance. The pages of a query without `lastN` over `observedAt` store the
//! versions of an instance in the order clause 4.5.5.3 puts them in, and a write
//! into the branch replaces the instance its `instanceId` names. Over `observedAt`
//! and `deletedAt` whatever restates an instance stands at its instant, on its
//! page. Over the two others it can stand on another page, once the entity is held
//! in parts: two alike of one holder are two. An entity another query of the
//! Snapshot stored is asked for whatever the query, since its order says nothing of
//! the other's.

use crate::executor::{entity_holders::EntityHolders, merged_last_n::MergedLastN};
use andromeda_context_space::snapshot_target::SnapshotTarget;
use andromeda_ngsi_ld_entity::document::instance_document::InstanceDocument;
use andromeda_ngsi_ld_lexicon::{capture_mark::CaptureMark, identifier::Identifier, instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_document::TemporalDocument;
use andromeda_temporal::{
    error::TemporalError,
    service::TemporalService,
    staged_part::{SettledWithBranch, SoughtByMoment, SoughtScope, StagedPart, StagedReading, name_unnamed},
};
use std::{collections::HashSet, mem};

/// What the temporal queries of a Snapshot stored in its branch.
#[derive(Debug)]
pub(super) struct BranchHistories {
    /// The mark of the identifiers given to the instances no holder named.
    mark: CaptureMark,
    /// The entities the queries before this one stored.
    stored: HashSet<Identifier>,
    /// The entities stored with an instance no holder named.
    unnamed: HashSet<Identifier>,
}

impl BranchHistories {
    /// The histories of a branch that holds none yet.
    pub(super) fn none() -> BranchHistories {
        BranchHistories {
            mark: CaptureMark::draw(),
            stored: HashSet::new(),
            unnamed: HashSet::new(),
        }
    }

    /// The mark of the identifiers the capture mints.
    pub(super) const fn mark(&self) -> CaptureMark {
        self.mark
    }

    /// Take in that a query stored the entities `captured`.
    pub(super) fn store(&mut self, captured: HashSet<Identifier>) {
        self.stored.extend(captured);
    }

    /// Note whether `document`, which is stored next, holds an instance no holder
    /// named.
    fn note(&mut self, document: &TemporalDocument) {
        let unnamed = |instance: &InstanceDocument| {
            // clone: an identity owns the identifier it is read from
            let identity = instance.instance_id().cloned().map(InstanceIdentity::from_identifier);
            identity.is_none_or(|identity| self.mark.is_of(&identity))
        };
        if document.axis_instances().any(|(_, instance)| unnamed(instance)) {
            self.unnamed.extend(document.id().cloned()); // clone: the note outlives the document
        }
    }
}

/// One evolution a page stores.
#[derive(Debug, PartialEq)]
pub(super) struct SettledDocument {
    /// The evolution.
    pub(super) document: TemporalDocument,
    /// The instances the branch holds that it stores under another identifier.
    pub(super) renamed: Vec<InstanceIdentity>,
}

/// What the page of a query knows of the entities the branch holds.
pub(super) struct StoredBefore<'p> {
    /// What the queries of the Snapshot stored.
    pub(super) histories: &'p mut BranchHistories,
    /// The entities this query stored.
    pub(super) captured: &'p HashSet<Identifier>,
    /// Who has a part of the entities the query met.
    pub(super) holders: &'p EntityHolders,
    /// The Temporal Property the pages follow, `None` where the pages are stored in
    /// the order of the versions they hold.
    pub(super) unsettled_on: Option<TimeProp>,
}

impl StoredBefore<'_> {
    /// Settle `documents`, the next page, with the instances `branch` holds, and
    /// hold what is new to it to `last_n`, where a source contributed to a query
    /// with one.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the branch.
    pub(super) async fn settle(
        &mut self,
        temporal: &TemporalService,
        branch: &SnapshotTarget,
        documents: Vec<TemporalDocument>,
        mut last_n: Option<&mut MergedLastN>,
    ) -> Result<Vec<SettledDocument>, TemporalError> {
        let mut settled = Vec::with_capacity(documents.len());
        for mut document in documents {
            let reading = document.id().and_then(|entity_id| self.reading_of(entity_id));
            let part = match reading {
                Some(reading) => temporal.staged_part(branch, &document, reading).await?,
                None => StagedPart::none(self.histories.mark),
            };
            if let Some(last_n) = last_n.as_deref_mut() {
                settled.extend(self.settle_last(document, part, last_n)?);
            } else {
                let SettledWithBranch { renamed, .. } = part.settle(&mut document);
                settled.push(SettledDocument { document, renamed });
            }
        }
        for SettledDocument { document, .. } in &settled {
            self.histories.note(document);
        }
        Ok(settled)
    }

    /// Settle `document` with `part`, what the branch holds of it, and hold it to
    /// `last_n`.
    ///
    /// An instance this query stored on an earlier page counted there, in whatever
    /// version. One the branch holds of another query's result counts here, and is
    /// stored again only where it is more current.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when a minted identifier is none.
    fn settle_last(&self, mut document: TemporalDocument, mut part: StagedPart, last_n: &mut MergedLastN) -> Result<Vec<SettledDocument>, TemporalError> {
        let mark = self.histories.mark;
        // clone: the count outlives the page
        let of_another_query = document.id().filter(|entity_id| self.histories.stored.contains(*entity_id)).cloned();
        let counted = match &of_another_query {
            Some(entity_id) => part.split_off(|instance_id| last_n.counted(entity_id, instance_id)),
            None => mem::replace(&mut part, StagedPart::none(mark)),
        };
        let SettledWithBranch { replacing, renamed, .. } = counted.settle(&mut document);
        let mut settled = Vec::new();
        if !replacing.is_empty() {
            settled.push(SettledDocument {
                document: document.split_instances(|_, instance| instance.instance_id().is_some_and(|instance_id| replacing.contains(instance_id))),
                renamed,
            });
        }
        last_n.cut(&mut document);
        let SettledWithBranch { met, renamed, .. } = part.settle(&mut document);
        if let Some(entity_id) = of_another_query {
            name_unnamed(&mut document, mark)?;
            let stored = settled.iter().map(|settled| &settled.document).chain([&document]);
            // clone: the count outlives the page
            let stored = stored
                .flat_map(TemporalDocument::axis_instances)
                .filter_map(|(_, instance)| instance.instance_id().cloned());
            last_n.count(entity_id, met.into_iter().chain(stored));
        }
        // An evolution leaves whole where every instance of it takes the place of one.
        if document.id().is_some() {
            settled.push(SettledDocument { document, renamed });
        }
        Ok(settled)
    }

    /// What of the entity `entity_id` is looked for in the branch, `None` where the
    /// page can hold nothing of it that is there and does not settle itself.
    fn reading_of(&self, entity_id: &Identifier) -> Option<StagedReading> {
        let restated = if self.histories.unnamed.contains(entity_id) {
            SoughtByMoment::Every
        } else {
            SoughtByMoment::Unnamed
        };
        let (by_moment, scope) = if self.histories.stored.contains(entity_id) {
            (restated, SoughtScope::Events)
        } else if self.captured.contains(entity_id) && self.holders.is_at_a_source(entity_id) {
            let by_moment = match self.unsettled_on? {
                TimeProp::Created | TimeProp::Modified if self.holders.is_in_parts(entity_id) => restated,
                TimeProp::Observed | TimeProp::Deleted | TimeProp::Created | TimeProp::Modified => SoughtByMoment::None,
            };
            // The Scopes of an entity are stored at once.
            (by_moment, SoughtScope::None)
        } else {
            return None;
        };
        Some(StagedReading {
            mark: self.histories.mark,
            by_moment,
            scope,
        })
    }
}
