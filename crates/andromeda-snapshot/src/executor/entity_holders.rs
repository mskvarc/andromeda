//! Who has a part of each entity a temporal capture met (clauses 4.5.7, 4.5.8 and
//! 5.7.4.4).
//!
//! One holder answers an instance once, so what it answered on one page is none of
//! what it answered on another, however alike the two are. Only the parts of two
//! holders can restate each other. This broker has one version of each instance. A
//! source may gather its answer from others and give two versions of one on two
//! pages, as a broker does that federates.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashMap;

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
pub(super) struct EntityHolders(HashMap<Identifier, Holders>);

impl EntityHolders {
    /// Note that `holder` has a part of the entity `entity_id`.
    pub(super) fn note(&mut self, entity_id: &Identifier, holder: &Holder) {
        // clone: the holders outlive the page they were met on
        let holders = self.0.entry(entity_id.clone()).or_insert_with(|| Holders::One(holder.clone()));
        if matches!(holders, Holders::One(met) if met != holder) {
            *holders = Holders::Several;
        }
    }

    /// Whether a source has a part of the entity `entity_id`.
    pub(super) fn is_at_a_source(&self, entity_id: &Identifier) -> bool {
        self.0.get(entity_id).is_some_and(|holders| *holders != Holders::One(Holder::Here))
    }

    /// Whether the entity `entity_id` is held in parts.
    pub(super) fn is_in_parts(&self, entity_id: &Identifier) -> bool {
        self.0.get(entity_id) == Some(&Holders::Several)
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
        for (met, at_a_source, in_parts) in [
            (vec![], false, false),
            (vec![Holder::Here, Holder::Here], false, false),
            (vec![source(1), source(1)], true, false),
            (vec![source(1), source(2), source(1)], true, true),
            (vec![Holder::Here, source(1)], true, true),
        ] {
            let mut holders = EntityHolders::default();
            for holder in &met {
                holders.note(&identifier(7), holder);
            }
            assert_eq!(
                (holders.is_at_a_source(&identifier(7)), holders.is_in_parts(&identifier(7))),
                (at_a_source, in_parts),
                "{met:?}"
            );
        }
    }
}
