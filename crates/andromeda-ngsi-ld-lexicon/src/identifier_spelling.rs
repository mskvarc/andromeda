//! An identifier held only as the spelling it is stored and compared in, for a
//! structure that keeps one for each of many resources.

use crate::identifier::{Identifier, IdentifierParseError};
use arcstr::ArcStr;
use derive_more::Display;
use std::borrow::Borrow;

/// An [`Identifier`] held only as the spelling it is stored and compared in, in
/// one allocation every clone shares.
///
/// An [`Identifier`] keeps its URI parsed as well, 88 bytes beside its text. A
/// structure that keeps an identifier for each of many resources, and only
/// hashes, compares and hands them on, holds this instead: a one-word handle
/// and one allocation of a reference count, a length and the text.
///
/// Two spellings are equal when their text is, which is how the store tells
/// two resources apart. Identifier equality is coarser for a URN: IETF RFC 8141
/// section 3 leaves the r-, q- and f-components out of URN equivalence, so two
/// identifiers that differ only there are equal as identifiers and distinct as
/// spellings, as they are in the store.
///
/// A spelling is made only from an [`Identifier`], so its text is always one an
/// identifier spells.
///
/// Spellings order by the bytes of their text, the order the store's `"C"`
/// collation gives the identifiers it holds, so a structure kept in this order
/// is read in the order the store pages them.
#[derive(Clone, Debug, Display, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[display("{_0}")]
pub struct IdentifierSpelling(ArcStr);

impl IdentifierSpelling {
    /// The spelling as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<&Identifier> for IdentifierSpelling {
    fn from(identifier: &Identifier) -> IdentifierSpelling {
        IdentifierSpelling(ArcStr::from(identifier.as_str()))
    }
}

// Parsing the spelling an identifier produced gives that identifier back. The
// conversion is fallible all the same, because that rests on each parser
// accepting its own output unchanged, which no type enforces.
impl TryFrom<&IdentifierSpelling> for Identifier {
    type Error = IdentifierParseError;

    fn try_from(spelling: &IdentifierSpelling) -> Result<Identifier, IdentifierParseError> {
        spelling.as_str().parse()
    }
}

// No derive produces `Borrow`. Sound because the derived `Hash`, `Eq` and `Ord`
// forward to the text, so a map keyed by spellings can be probed with an
// identifier's own spelling without allocating a second one.
impl Borrow<str> for IdentifierSpelling {
    fn borrow(&self) -> &str {
        self.0.as_str()
    }
}

#[cfg(test)]
mod tests {
    use crate::{identifier::Identifier, identifier_spelling::IdentifierSpelling};
    use pretty_assertions::assert_eq;
    use std::{collections::HashSet, ptr};

    fn identifier(raw: &str) -> Identifier {
        raw.parse().expect("a well-formed identifier")
    }

    #[test]
    fn a_spelling_parses_back_into_the_identifier_it_was_made_from() {
        for (written, stored) in [
            ("urn:ngsi-ld:Vehicle:A", "urn:ngsi-ld:Vehicle:A"),
            ("URN:NGSI-LD:Vehicle:A", "urn:ngsi-ld:Vehicle:A"),
            ("HTTPS://Example.com/vehicles/1", "https://example.com/vehicles/1"),
            ("urn:ngsi-ld:Ciudad:Par\u{ed}s", "urn:ngsi-ld:Ciudad:Par\u{ed}s"),
            ("https://example.com/Ciudad/Par\u{ed}s", "https://example.com/Ciudad/Par\u{ed}s"),
        ] {
            let original = identifier(written);
            let spelling = IdentifierSpelling::from(&original);
            assert_eq!(spelling.as_str(), stored, "{written}");
            assert_eq!(Identifier::try_from(&spelling), Ok(original), "{written}");
        }
    }

    #[test]
    fn every_clone_of_a_spelling_shares_its_text() {
        let spelling = IdentifierSpelling::from(&identifier("urn:ngsi-ld:Vehicle:A"));
        let clone = spelling.clone();
        assert!(ptr::eq(spelling.as_str(), clone.as_str()));
    }

    /// The store compares the text, and the f-component is part of it.
    #[test]
    fn urns_differing_only_in_an_f_component_are_two_spellings() {
        let plain = identifier("urn:ngsi-ld:Vehicle:A");
        let fragment = identifier("urn:ngsi-ld:Vehicle:A#front");
        assert_ne!(IdentifierSpelling::from(&plain), IdentifierSpelling::from(&fragment));
    }

    /// UTF-8 keeps code point order in its bytes, so `z` (0x7A) sorts before
    /// `é` (0xC3 0xA9) before U+10000 (0xF0 ...), and `h` before `u`.
    #[test]
    fn spellings_order_by_the_bytes_the_store_collates() {
        let spellings = [
            "urn:ngsi-ld:V:\u{10000}",
            "urn:ngsi-ld:a",
            "urn:ngsi-ld:V:\u{e9}",
            "https://a/b",
            "urn:ngsi-ld:V:z",
        ]
        .map(identifier);
        let mut ordered: Vec<IdentifierSpelling> = spellings.iter().map(IdentifierSpelling::from).collect();
        ordered.sort();
        let mut written: Vec<&str> = spellings.iter().map(Identifier::as_str).collect();
        written.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
        assert_eq!(ordered.iter().map(IdentifierSpelling::as_str).collect::<Vec<_>>(), written);
        assert_eq!(
            written,
            vec![
                "https://a/b",
                "urn:ngsi-ld:V:z",
                "urn:ngsi-ld:V:\u{e9}",
                "urn:ngsi-ld:V:\u{10000}",
                "urn:ngsi-ld:a"
            ]
        );
    }

    #[test]
    fn a_set_of_spellings_is_probed_with_an_identifiers_own_spelling() {
        let held = identifier("https://example.com/vehicles/1");
        let spellings = HashSet::from([IdentifierSpelling::from(&held)]);
        assert!(spellings.contains(held.as_str()));
        assert!(!spellings.contains(identifier("https://example.com/vehicles/2").as_str()));
    }
}
