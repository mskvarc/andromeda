//! The NGSI-LD scope path grammar (ETSI GS CIM 009 clause 4.18).

// `RegularGrammar` emits an undocumented error type and an undocumented owned
// accessor alongside the grammar type below, and an item-level allow does not
// reach macro-generated siblings. Fencing them here keeps the crate-level deny
// live for every hand-written item in the concept's other files.
#![expect(missing_docs, reason = "generated grammar items are documented by the source grammar")]

use static_regular_grammar::RegularGrammar;

/// A validated NGSI-LD scope path (ETSI GS CIM 009 clause 4.18).
///
/// Scope paths are hierarchical, slash-separated labels like `/Madrid/Gardens/ParqueNorte`.
/// Each level starts with a Unicode letter, followed by Unicode letters, digits, or
/// underscores. The special value `urn:ngsi-ld:null` represents a deleted scope.
#[derive(RegularGrammar, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[grammar(file = "grammar/.generated/scope.abnf")]
pub struct Scope(str);

#[cfg(test)]
mod tests {
    use crate::scope::grammar::{InvalidScope, Scope};

    /// Clause 4.18: a Scope is `/`-separated levels, each a letter followed
    /// by letters, digits or underscores, the leading `/` optional, or the
    /// NGSI-LD Null.
    #[test]
    fn a_path_of_letter_led_levels_or_the_null_uri_is_a_scope_as_written() {
        for row in [
            "/Madrid",
            "Madrid",
            "/Madrid/Gardens/ParqueNorte",
            "/CompanyA/OrganizationB/UnitC",
            "/Company_A/Org_B",
            "/Floor1/Room42",
            "urn:ngsi-ld:null",
            "/M\u{00fc}nchen/Stra\u{00df}e",
        ] {
            pretty_assertions::assert_eq!(Scope::new(row).ok().map(Scope::as_str), Some(row), "{row:?}");
        }
    }

    #[test]
    fn a_text_outside_the_scope_grammar_is_refused_carrying_the_text() {
        for row in ["", "/", "/A/B/", "/A//B", "/1Floor", "/_hidden", "/A/B-C", "/A B", "urn:ngsi-ld:nul"] {
            assert!(matches!(Scope::new(row), Err(InvalidScope(text)) if text == row), "{row:?}");
        }
    }
}
