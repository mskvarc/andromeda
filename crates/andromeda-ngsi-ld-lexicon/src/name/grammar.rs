//! The NGSI-LD short-name grammar (ETSI GS CIM 009 clause 4.6.2).

// `RegularGrammar` emits an undocumented error type and an undocumented owned
// accessor alongside the grammar type below, and an item-level allow does not
// reach macro-generated siblings. Fencing them here keeps the crate-level deny
// live for every hand-written item in the concept's other files.
#![expect(missing_docs, reason = "generated grammar items are documented by the source grammar")]

use static_regular_grammar::RegularGrammar;

/// A validated NGSI-LD short name (ETSI GS CIM 009 v1.9.1, clause 4.6.2).
///
/// A name starts with a Unicode letter followed by zero or more Unicode
/// letters, digits, or underscores; optionally suffixed with a colon and a
/// second such body (the `prefix:localName` form from the spec).
/// Examples: `"temperature"`, `"Building"`, `"speed_limit"`, `"ngsild:speed"`.
///
/// This type validates short/compact names only, not expanded IRIs.
#[derive(RegularGrammar, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[grammar(file = "grammar/.generated/name.abnf")]
pub struct Name(str);

#[cfg(test)]
mod tests {
    use crate::name::grammar::{InvalidName, Name};

    /// Clause 4.6.2: `name = unicodeLetter *nameChar`, `nameChar =
    /// unicodeNumber / unicodeLetter / "_"`, optionally prefixed by such a
    /// name and a colon.
    #[test]
    fn a_letter_led_body_alone_or_after_a_prefix_is_a_name_as_written() {
        for row in [
            "temperature",
            "Building",
            "speed_limit",
            "sensor42",
            "x",
            "M\u{00fc}nchen",
            "BUILDING",
            "ngsild:speed",
            "schema:sensor42",
            "x:y",
        ] {
            pretty_assertions::assert_eq!(Name::new(row).ok().map(Name::as_str), Some(row), "{row:?}");
        }
    }

    #[test]
    fn a_text_outside_the_name_grammar_is_refused_carrying_the_text() {
        for row in [
            "",
            "42sensor",
            "_private",
            "speed-limit",
            "my name",
            "a/b",
            "a.b",
            "a:",
            ":a",
            "a:b:c",
            "a:1b",
            "1a:b",
            "https://example.org/speed",
        ] {
            assert!(matches!(Name::new(row), Err(InvalidName(text)) if text == row), "{row:?}");
        }
    }
}
