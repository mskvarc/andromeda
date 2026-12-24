//! Who has a part of each entity a temporal capture met (clauses 4.5.7, 4.5.8 and
//! 5.7.4.4).
//!
//! One holder answers an instance once, so what it answered on one page is none of
//! what it answered on another, however alike the two are. Only the parts of two
//! holders can restate each other. Two versions of an instance that carry one
//! `instanceId` are told by it, whoever answers them.

use andromeda_ngsi_ld_lexicon::{capture_mark::HolderSet, identifier::Identifier};
use indexmap::IndexSet;
use std::collections::{HashMap, HashSet};

/// A holder of a part of an entity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Holder {
    /// This broker.
    Here,
    /// The source of a registration.
    Source(Option<Identifier>),
}

/// The holders met of one entity.
#[derive(Debug, PartialEq, Eq)]
enum Holders {
    /// This one alone.
    One(Holder),
    /// More than one.
    Several,
}

/// The holders of the entities a capture met.
#[derive(Debug, Default)]
pub(super) struct EntityHolders {
    /// Who has a part of each entity.
    met: HashMap<Identifier, Holders>,
    /// The entities this broker has a part of.
    here: HashSet<Identifier>,
    /// The sources met, each at its number.
    sources: IndexSet<Option<Identifier>>,
}

impl EntityHolders {
    /// Note that `holder` has a part of the entity `entity_id`.
    pub(super) fn note(&mut self, entity_id: &Identifier, holder: &Holder) {
        // clone: the holders outlive the page they were met on
        if *holder == Holder::Here && !self.here.contains(entity_id) {
            self.here.insert(entity_id.clone());
        }
        let holders = self.met.entry(entity_id.clone()).or_insert_with(|| Holders::One(holder.clone()));
        if matches!(holders, Holders::One(met) if met != holder) {
            *holders = Holders::Several;
        }
    }

    /// The source of `registration`, by the number the capture gave it.
    pub(super) fn source(&mut self, registration: Option<&Identifier>) -> HolderSet {
        // clone: the number is of the source for the rest of the capture
        HolderSet::of(self.sources.insert_full(registration.cloned()).0)
    }

    /// Whether this broker has a part of the entity `entity_id`.
    pub(super) fn is_here(&self, entity_id: &Identifier) -> bool {
        self.here.contains(entity_id)
    }

    /// The entities this broker has a part of.
    pub(super) const fn here(&self) -> &HashSet<Identifier> {
        &self.here
    }

    /// Whether the entity `entity_id` is held in parts.
    pub(super) fn is_in_parts(&self, entity_id: &Identifier) -> bool {
        self.met.get(entity_id) == Some(&Holders::Several)
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        entity_holders::{EntityHolders, Holder},
        history_fixture::identifier,
    };
    use pretty_assertions::assert_eq;

    #[test]
    fn an_entity_is_in_parts_once_two_holders_have_one() {
        let source = |number| Holder::Source(Some(identifier(number)));
        for (met, here, in_parts) in [
            (vec![], false, false),
            (vec![Holder::Here, Holder::Here], true, false),
            (vec![source(1), source(1)], false, false),
            (vec![source(1), source(2), source(1)], false, true),
            (vec![Holder::Here, source(1)], true, true),
            (vec![source(1), Holder::Here], true, true),
        ] {
            let mut holders = EntityHolders::default();
            for holder in &met {
                holders.note(&identifier(7), holder);
            }
            let entity = identifier(7);
            assert_eq!((holders.is_here(&entity), holders.is_in_parts(&entity)), (here, in_parts), "{met:?}");
        }
    }
}
