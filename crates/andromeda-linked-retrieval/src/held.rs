//! The identifiers a requester already holds when it asks the remainder of the
//! system for one Linked Entity, which a holder is told as clause 4.5.23
//! `containedBy`.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use indexmap::IndexSet;

/// What one fetch from the remainder of the system passes on as already held:
/// every identifier the traversal holds, in traversal order, except the
/// Linked Entity the fetch asks for.
///
/// Every fetch of one level is told the same identifiers but its own, so the
/// view borrows the traversal's guard instead of copying it for each fetch.
#[derive(Debug, Clone, Copy)]
pub struct HeldIdentifiers<'h> {
    /// Every identifier the traversal holds, in traversal order, the asked
    /// Linked Entity's own included.
    visited: &'h IndexSet<Identifier>,
    /// The Linked Entity the fetch asks for, which a holder is not told is
    /// held: it would then send back nothing.
    asked: &'h Identifier,
}

impl<'h> HeldIdentifiers<'h> {
    /// The identifiers of `visited` other than `asked`.
    #[must_use]
    pub const fn new(visited: &'h IndexSet<Identifier>, asked: &'h Identifier) -> HeldIdentifiers<'h> {
        HeldIdentifiers { visited, asked }
    }

    /// Every held identifier, in traversal order.
    pub fn identifiers(&self) -> impl Iterator<Item = &'h Identifier> + use<'h> {
        let asked = self.asked;
        self.visited.iter().filter(move |id| *id != asked)
    }
}

#[cfg(test)]
mod tests {
    use crate::held::HeldIdentifiers;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use indexmap::IndexSet;
    use pretty_assertions::assert_eq;

    fn id(raw: &str) -> Identifier {
        format!("urn:ngsi-ld:T:{raw}").parse().expect("valid URI")
    }

    #[test]
    fn every_visited_identifier_but_the_asked_one_is_held_in_traversal_order() {
        let visited: IndexSet<Identifier> = [id("C"), id("A"), id("B"), id("D")].into_iter().collect();
        let asked = id("B");
        let held: Vec<&Identifier> = HeldIdentifiers::new(&visited, &asked).identifiers().collect();
        assert_eq!(held, vec![&id("C"), &id("A"), &id("D")]);
    }

    #[test]
    fn nothing_is_held_when_the_asked_identifier_is_all_that_was_visited() {
        let visited: IndexSet<Identifier> = [id("B")].into_iter().collect();
        let asked = id("B");
        assert_eq!(HeldIdentifiers::new(&visited, &asked).identifiers().count(), 0);
    }
}
