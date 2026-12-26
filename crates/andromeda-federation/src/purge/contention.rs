//! Purges of one source that would hide entities from each other (clause 5.6.21.4).
//!
//! Where two purges that delete what the client's filters read name an entity, the first to be
//! carried out can hide it from the other, and no order helps. They are settled before they
//! are sent. For those that name the same entities, and for those that hide nothing that is
//! left, that needs nothing else. For others the source has to tell which entities each names,
//! and is asked before anything is deleted. It is asked as well where a request has no place
//! for a registered `idPattern` beside the client's (clause 4.3.6.1).

use crate::{
    purge::{
        settlement::{hide_nothing_left, settled},
        source_purge::SourcePurge,
        turns::PurgeTurn,
    },
    source_key::SourceKey,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use indexmap::IndexMap;
use std::collections::HashMap;

/// The purges of one client request, by whether their sources have to be asked first.
#[derive(Default)]
pub(crate) struct PurgeContention<'a> {
    /// Those that can be sent as they are.
    pub(crate) ready: Vec<SourcePurge<'a>>,
    /// Those whose entities have to be known one by one, the ones that may name one entity
    /// together.
    pub(crate) to_ask: Vec<Vec<SourcePurge<'a>>>,
}

impl<'a> PurgeContention<'a> {
    /// What of `purges`, those of every registration, is ready.
    pub(crate) fn among(purges: Vec<SourcePurge<'a>>) -> PurgeContention<'a> {
        let mut by_source: IndexMap<SourceKey<'a>, Vec<SourcePurge<'a>>> = IndexMap::new();
        for purge in purges {
            by_source.entry(SourceKey::of(purge.lead())).or_default().push(purge);
        }
        let mut contention = PurgeContention::default();
        for group in by_source.into_values().flat_map(contending) {
            contention.add(group);
        }
        contention
    }

    /// Add `group`, purges of one source that may name one entity.
    fn add(&mut self, group: Vec<SourcePurge<'a>>) {
        let name_the_same = group
            .first()
            .is_none_or(|first| group.iter().all(|purge| first.selection.names_the_same_as(&purge.selection)));
        if !group.iter().all(|purge| purge.selection.is_settled()) {
            self.to_ask.push(group);
        } else if name_the_same {
            match settled(group) {
                Ok(purges) => self.ready.extend(purges),
                Err(group) => self.to_ask.push(group),
            }
        } else if hide_nothing_left(&group) {
            self.ready.extend(group.into_iter().flat_map(SourcePurge::apart));
        } else {
            self.to_ask.push(group);
        }
    }
}

/// `purges`, those of one source, in groups no two of which contend for an entity: two
/// contend where both delete what the filters read of one.
///
/// A source can have thousands of registrations that each name an entity by its identifier,
/// so these are told apart by their identifiers, and only the others one by one.
fn contending(purges: Vec<SourcePurge<'_>>) -> Vec<Vec<SourcePurge<'_>>> {
    let mut group_of: Vec<usize> = (0..purges.len()).collect();
    let mut listed: HashMap<&Identifier, usize> = HashMap::new();
    let mut last: Vec<(usize, &SourcePurge<'_>)> = Vec::new();
    let mut broad: Vec<(usize, &SourcePurge<'_>)> = Vec::new();
    for (at, purge) in purges.iter().enumerate().filter(|(_, purge)| purge.turn() == PurgeTurn::Last) {
        let mut contending: Vec<usize> = Vec::new();
        let others = if let Some(ids) = purge.selection.identifiers() {
            contending.extend(ids.iter().map(|id| *listed.entry(id).or_insert(at)));
            &broad
        } else {
            &last
        };
        let sharing = others.iter().filter(|(_, other)| purge.selection.may_share_an_entity_with(&other.selection));
        contending.extend(sharing.map(|(other, _)| *other));
        if purge.selection.identifiers().is_none() {
            broad.push((at, purge));
        }
        last.push((at, purge));
        for other in contending {
            join(&mut group_of, other, at);
        }
    }
    let mut groups: IndexMap<usize, Vec<SourcePurge<'_>>> = IndexMap::new();
    for (group, purge) in group_of.into_iter().zip(purges) {
        groups.entry(group).or_default().push(purge);
    }
    groups.into_values().collect()
}

/// Make the groups of the purges `one` and `other` one.
fn join(group_of: &mut [usize], one: usize, other: usize) {
    if let (Some(&from), Some(&to)) = (group_of.get(one), group_of.get(other))
        && from != to
    {
        group_of.iter_mut().filter(|group| **group == from).for_each(|group| *group = to);
    }
}
