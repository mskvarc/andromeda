//! What one context source contributed to the Entity Map of a read
//! (Table 5.2.39-2).

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::collections::HashSet;

/// What one registration's context source contributed to a read, for the
/// `EntityMap` of the request (Table 5.2.39-2): the entities it returned and
/// the map it answered with.
///
/// A contribution is what the map records about a source, so it lives beside
/// the map rather than beside the forwarding that produced it: a minted map
/// attributes each entity to the source that holds it, a reused one records the
/// map its source answered with, and the clause 4.3.6.7 pruning counts the
/// source as consulted for this page where it answered in full.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceContribution {
    /// The registration whose source answered.
    pub registration: Identifier,
    /// The entities it returned.
    pub entity_ids: Vec<Identifier>,
    /// Whether they are all it holds of what it was asked.
    pub extent: AnswerExtent,
    /// The `EntityMap` it used, when it returned one for the only read its
    /// registration was sent: a map pins the request that created it (clause
    /// 5.5.14), so none of the maps of a registration sent several reads is
    /// linked.
    pub linked_map: Option<Identifier>,
}

/// How much of what it was asked a context source answered, which decides what
/// its silence on an entity means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerExtent {
    /// All of it: an entity it did not return, it does not hold or found not to
    /// match.
    InFull,
    /// Less, or nobody knows how much: it failed, was not asked while it cooled
    /// down, stopped short or warned of something it left out. Nothing is known
    /// about an entity it did not return.
    InPart,
}

/// The registrations among `contributions` whose sources answered in full.
///
/// A registration is sent several reads where several of its information blocks
/// cover the request or its identifiers do not fit one, and an entity can be
/// left out by any of them, so it answered in full only when it did each one.
#[must_use]
pub fn answered_in_full(contributions: &[SourceContribution]) -> HashSet<Identifier> {
    let in_part: HashSet<&Identifier> = contributions
        .iter()
        .filter(|contribution| contribution.extent == AnswerExtent::InPart)
        .map(|contribution| &contribution.registration)
        .collect();
    let registrations = contributions.iter().map(|contribution| &contribution.registration);
    registrations.filter(|registration| !in_part.contains(registration)).cloned().collect() // clone: the set outlives the contributions, whose entities are taken
}

/// Each registration among `contributions` that answered with a map, beside
/// that map.
///
/// The pairs are named by a declared `Send` bound rather than by the closure
/// that picks them, so a caller holding them across an await is proven
/// `Send` from the bound alone.
pub fn linked_maps(contributions: &[SourceContribution]) -> impl Iterator<Item = (&Identifier, &Identifier)> + Send {
    contributions
        .iter()
        .filter_map(|contribution| contribution.linked_map.as_ref().map(|linked| (&contribution.registration, linked)))
}

#[cfg(test)]
mod tests {
    use crate::contribution::{AnswerExtent, SourceContribution, answered_in_full};

    fn contribution(registration: &str, extent: AnswerExtent) -> SourceContribution {
        SourceContribution {
            registration: registration.parse().expect("a valid test identifier"),
            entity_ids: Vec::new(),
            extent,
            linked_map: None,
        }
    }

    /// Clause 4.3.6.3 sends a registration a read for each of its information
    /// blocks, and one that failed leaves its entities unchecked whatever the
    /// others answered, before it or after.
    #[test]
    fn a_registration_answered_in_full_when_each_of_its_reads_did() {
        let contributions = [
            contribution("urn:r:whole", AnswerExtent::InFull),
            contribution("urn:r:first-failed", AnswerExtent::InPart),
            contribution("urn:r:first-failed", AnswerExtent::InFull),
            contribution("urn:r:whole", AnswerExtent::InFull),
            contribution("urn:r:last-failed", AnswerExtent::InFull),
            contribution("urn:r:last-failed", AnswerExtent::InPart),
            contribution("urn:r:failed", AnswerExtent::InPart),
        ];
        let whole = ["urn:r:whole".parse().expect("a valid test identifier")];
        pretty_assertions::assert_eq!(answered_in_full(&contributions), whole.into());
    }
}
