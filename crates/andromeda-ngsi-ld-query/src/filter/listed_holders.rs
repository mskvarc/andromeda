//! Which of the entities a query's Relationships name a store lists for the
//! context sources to be asked for (clauses 4.3.6.7 and 4.5.23.1).

use crate::{filter::reading::source_held_targets::SourceHeldTargets, pattern::Pattern};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashSet;

/// The entities a listing of what Relationships name holds, by who holds them.
#[derive(Debug, Clone, Copy)]
pub enum ListedHolders<'l> {
    /// Those the store holds nothing of, each declared of a type: with whole
    /// Entities the ones it holds are complete.
    SourcesAlone,
    /// Those the store holds too, by the types it holds them of: with split
    /// Entities a source may hold a further part of each.
    EveryHolder {
        /// For each Relationship crossed before the last, the entities it names
        /// that the next one is not read on, since they were assembled from
        /// their parts and are followed from there.
        passed_over: &'l [Option<&'l SourceHeldTargets>],
        /// The entities of a type left out that are listed all the same. A
        /// tenant stores as many as it likes of a type a source is registered
        /// for one entity of, and only that one can be asked for.
        registered: &'l RegisteredIdentifiers,
        /// Those listed all the same where the store holds them, beside
        /// `registered`. An auxiliary source is asked for an entity that exists and
        /// never for a missing one (clause 4.3.6.2), so what it is registered for is
        /// listed of the entities stored here alone.
        supplemented: &'l RegisteredIdentifiers,
    },
    /// Those `ids` identifies and no other, whoever holds them, each by every type it is
    /// stored with or declared of: what the Relationships say of entities known
    /// already.
    Identified {
        /// For each Relationship crossed before the last, the entities it names that the
        /// next one is not read on.
        passed_over: &'l [Option<&'l SourceHeldTargets>],
        /// The entities.
        ids: &'l [Identifier],
    },
}

/// How the registrations of context sources identify the entities they name one
/// by one, or by a pattern (clause 5.2.8).
#[derive(Debug, Clone, Default)]
pub struct RegisteredIdentifiers {
    /// The identifiers.
    pub ids: Vec<Identifier>,
    /// The patterns.
    pub patterns: Vec<Pattern>,
}

impl RegisteredIdentifiers {
    /// Take over what `other` identifies. A pattern is a test of its own on every
    /// entity named, so each is kept once.
    pub fn absorb(&mut self, other: RegisteredIdentifiers) {
        self.ids.extend(other.ids);
        for pattern in other.patterns {
            if !self.patterns.contains(&pattern) {
                self.patterns.push(pattern);
            }
        }
    }

    /// Whether they identify no entity.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.patterns.is_empty()
    }

    /// Those of `ids` that none of them identifies.
    pub fn unidentified<'i>(&self, ids: impl IntoIterator<Item = &'i Identifier>) -> Vec<&'i Identifier> {
        let named: HashSet<&Identifier> = self.ids.iter().collect();
        ids.into_iter()
            .filter(|id| !named.contains(id) && !self.patterns.iter().any(|pattern| pattern.is_match(id.as_str())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::filter::listed_holders::RegisteredIdentifiers;

    #[test]
    fn a_pattern_two_registrations_name_is_kept_once() {
        let of = |id: &str, pattern: &str| RegisteredIdentifiers {
            ids: vec![id.parse().expect("an identifier")],
            patterns: vec![pattern.parse().expect("a pattern")],
        };
        let mut registered = of("urn:r:1", "^urn:r:");
        registered.absorb(of("urn:r:2", "^urn:r:"));
        registered.absorb(of("urn:f:1", "^urn:f:"));
        pretty_assertions::assert_eq!((registered.ids.len(), registered.patterns.len()), (3, 2));
    }

    #[test]
    fn an_entity_neither_an_identifier_nor_a_pattern_names_is_unidentified() {
        let registered = RegisteredIdentifiers {
            ids: vec!["urn:r:1".parse().expect("an identifier")],
            patterns: vec!["^urn:f:".parse().expect("a pattern")],
        };
        let ids = ["urn:r:1", "urn:f:9", "urn:r:2"].map(|id| id.parse().expect("an identifier"));
        pretty_assertions::assert_eq!(registered.unidentified(&ids), [&ids[2]]);
    }
}
