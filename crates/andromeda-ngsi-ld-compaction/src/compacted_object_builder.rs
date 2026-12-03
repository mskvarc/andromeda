//! A compacted object while the walk writes it.
//!
//! The walk adds an object's members in the order it meets them, which is the
//! stored order of the state, not the order of the names. The builder keeps
//! them in that order and puts them in name order once, when the object is
//! finished, so an object of n members costs n log n to build whatever order
//! its members arrive in.
//!
//! The add-value rule looks up the name it adds under, so a held name is found
//! by a scan of the members while the object is small and through a hash index
//! of the names once it holds, or is created with room for, [`INDEXED_FROM`]
//! members. Names stay distinct, and a held name keeps its place and its first
//! key, as an ordered map keeps them.
//!
//! The object under a `@language` container term is a map the walk adds an
//! entry to for each item placed under the term: a language-tagged string
//! under its language, anything else under `@none`. It stays open, as a
//! builder of its own, until the object holding it is finished or its member
//! is read.

use crate::{
    compacted::{Compacted, CompactedMember, CompactedObject},
    compacted_key::CompactedKey,
    undecidable::Undecidable,
};
use foldhash::fast::RandomState;
use std::{collections::HashMap, mem, sync::Arc};

/// The member count from which an object looks its names up through a hash
/// index rather than a scan of its members. An object created with room for
/// this many members or more holds the index from the start; any other builds
/// it when it comes to hold this many.
const INDEXED_FROM: usize = 16;

/// The positions of an object's members, by name.
type MemberIndex = HashMap<Arc<str>, usize, RandomState>;

/// A compacted object being written: its members in the order they were
/// added, each name once.
#[derive(Debug, Default)]
pub(crate) struct CompactedObjectBuilder<'a> {
    /// The members, in the order their names were first added. The member of
    /// an open language map holds a placeholder (`null`, or an empty object
    /// for a reopened one) until the map is closed.
    members: Vec<CompactedMember<'a>>,
    /// The position of each member by name. Kept from the start when the
    /// object is created with room for [`INDEXED_FROM`] members or more,
    /// otherwise from the member that brings it to [`INDEXED_FROM`] on;
    /// `None` before that, where a scan finds a name.
    index: Option<MemberIndex>,
    /// The language maps still open, by the position of their member, in
    /// ascending position.
    open_maps: Vec<OpenMap<'a>>,
}

/// A language map held open in the object that holds it.
#[derive(Debug)]
struct OpenMap<'a> {
    /// The position of the map's member in the holding object.
    position: usize,
    /// The map's entries so far.
    map: CompactedObjectBuilder<'a>,
}

impl<'a> CompactedObjectBuilder<'a> {
    /// An object without members.
    pub(crate) const fn new() -> CompactedObjectBuilder<'a> {
        CompactedObjectBuilder {
            members: Vec::new(),
            index: None,
            open_maps: Vec::new(),
        }
    }

    /// An object without members, with room for `members`, which it fills
    /// without growing; its name index is made up front when `members` is
    /// [`INDEXED_FROM`] or more.
    pub(crate) fn with_capacity(members: usize) -> CompactedObjectBuilder<'a> {
        CompactedObjectBuilder {
            members: Vec::with_capacity(members),
            index: (members >= INDEXED_FROM).then(|| MemberIndex::with_capacity_and_hasher(members, RandomState::default())),
            open_maps: Vec::new(),
        }
    }

    /// An object holding the members of the finished `object`, for more to
    /// be added.
    fn reopened(object: CompactedObject<'a>) -> CompactedObjectBuilder<'a> {
        let members = object.into_members();
        let index = (members.len() >= INDEXED_FROM).then(|| index_of(&members));
        CompactedObjectBuilder {
            members,
            index,
            open_maps: Vec::new(),
        }
    }

    /// Set the member `key` to `value`, replacing whatever it held; a held
    /// name keeps its first key.
    pub(crate) fn insert(&mut self, key: impl Into<CompactedKey>, value: Compacted<'a>) {
        let key = key.into();
        match self.position(&key) {
            Some(found) => {
                self.close(found);
                if let Some((_, held)) = self.members.get_mut(found) {
                    *held = value;
                }
            }
            None => self.push(key, value),
        }
    }

    /// The member `key`, for mutation; a language map held under `key` is
    /// closed first.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut Compacted<'a>> {
        let found = self.position(key)?;
        self.close(found);
        self.members.get_mut(found).map(|(_, value)| value)
    }

    /// The object's only member, when it holds exactly one and that one is
    /// not an open language map.
    pub(crate) const fn only_member(&self) -> Option<&CompactedMember<'a>> {
        if !self.open_maps.is_empty() {
            return None;
        }
        match self.members.as_slice() {
            [only] => Some(only),
            [] | [_, _, ..] => None,
        }
    }

    /// The language map held under `key`, for an entry to be added: a new
    /// empty map when `key` holds nothing, the held object reopened when it
    /// holds one, refused when it holds anything else.
    pub(crate) fn language_map(&mut self, key: &CompactedKey) -> Result<&mut CompactedObjectBuilder<'a>, Undecidable> {
        let slot = match self.position(key) {
            None => {
                let position = self.members.len();
                self.push(key.clone(), Compacted::Null);
                self.open(position, CompactedObjectBuilder::new())
            }
            Some(found) => match self.open_maps.binary_search_by_key(&found, |open| open.position) {
                Ok(slot) => slot,
                Err(_) => self.reopen(found)?,
            },
        };
        self.open_maps.get_mut(slot).map(|open| &mut open.map).ok_or(Undecidable::CollidingEntry)
    }

    /// The finished object: every open language map closed, the members in
    /// the order of their names compared as bytes.
    pub(crate) fn finish(self) -> CompactedObject<'a> {
        let CompactedObjectBuilder { mut members, open_maps, .. } = self;
        for open in open_maps {
            if let Some((_, value)) = members.get_mut(open.position) {
                *value = Compacted::Object(open.map.finish());
            }
        }
        CompactedObject::of_distinct(members)
    }

    /// Where the member `key` is.
    fn position(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self.members.iter().position(|(name, _)| **name == *key),
        }
    }

    /// Add a member under a name the object does not hold.
    fn push(&mut self, key: CompactedKey, value: Compacted<'a>) {
        if let Some(index) = &mut self.index {
            index.insert(Arc::clone(key.text()), self.members.len());
        }
        self.members.push((key, value));
        if self.index.is_none() && self.members.len() >= INDEXED_FROM {
            self.index = Some(index_of(&self.members));
        }
    }

    /// Hold the object of the member at `position` open as a language map;
    /// the slot it is held at. A member holding anything but an object is
    /// refused, as an entry cannot be added to it.
    fn reopen(&mut self, position: usize) -> Result<usize, Undecidable> {
        let Some((_, Compacted::Object(object))) = self.members.get_mut(position) else {
            return Err(Undecidable::CollidingEntry);
        };
        let object = mem::take(object);
        Ok(self.open(position, CompactedObjectBuilder::reopened(object)))
    }

    /// Hold `map` open for the member at `position`; the slot it is held at.
    fn open(&mut self, position: usize, map: CompactedObjectBuilder<'a>) -> usize {
        let slot = self.open_maps.partition_point(|open| open.position < position);
        self.open_maps.insert(slot, OpenMap { position, map });
        slot
    }

    /// Close the language map held open for the member at `position`, if
    /// one is.
    fn close(&mut self, position: usize) {
        let Ok(slot) = self.open_maps.binary_search_by_key(&position, |open| open.position) else {
            return;
        };
        let open = self.open_maps.remove(slot);
        if let Some((_, value)) = self.members.get_mut(position) {
            *value = Compacted::Object(open.map.finish());
        }
    }
}

/// The position of each of `members` by name.
fn index_of(members: &[CompactedMember<'_>]) -> MemberIndex {
    let mut index = MemberIndex::with_capacity_and_hasher(members.len().max(INDEXED_FROM), RandomState::default());
    index.extend(members.iter().enumerate().map(|(position, (name, _))| (Arc::clone(name.text()), position)));
    index
}

#[cfg(test)]
mod tests;
