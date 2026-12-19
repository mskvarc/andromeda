//! RFC 4647 extended language ranges holding a wildcard, the target
//! languages of a `q` bracket that no language tag spells.
//!
//! The `language-ranges` level of the `q_target_languages` extension reads
//! every target language of a `q` bracket as an RFC 4647 section 2.2 extended
//! language range. A range without a `*` subtag is spelled exactly like the
//! RFC 5646 tag it names, so [`LanguageRange`] holds only the ranges no tag
//! can spell, and a tag read as a range filters through the extended range it
//! spells.

use endonym::{
    range::{ExtendedRange, ParseError},
    tag::LanguageTag,
};
use thiserror::Error;

/// The text of the extended language range that is the wildcard alone, which
/// clause 4.9 gives to the every-language marker `[*]`.
const LONE_WILDCARD: &str = "*";

/// An RFC 4647 section 2.2 extended language range holding at least one `*`
/// subtag: `de-*-DE`, `*-GB`, `en-*`.
///
/// A `*` alone is not one: clause 4.9 gives `[*]` to the every-language
/// marker. Ranges compare case-insensitively (RFC 4647 section 2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, derive_more::Display, serde::Serialize)]
#[display("{_0}")]
pub struct LanguageRange(ExtendedRange);

/// Why a text is not an extended language range with a wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LanguageRangeError {
    /// The text is outside the RFC 4647 section 2.2 extended range grammar.
    #[error("not an extended language range: {0}")]
    Malformed(#[source] ParseError),
    /// No subtag is `*`, so the text is a language tag or nothing.
    #[error("a language range without a '*' subtag is a language tag")]
    NoWildcard,
    /// The text is `*` alone, the clause 4.9 every-language marker.
    #[error("'*' alone selects every language, it is not a language range")]
    LoneWildcard,
}

impl LanguageRange {
    /// Validate `text` as an extended language range holding a wildcard.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageRangeError::Malformed`] with the first defect of a
    /// text outside the RFC 4647 section 2.2 grammar,
    /// [`LanguageRangeError::NoWildcard`] for a text with no `*` subtag and
    /// [`LanguageRangeError::LoneWildcard`] for `*` alone.
    pub fn new(text: String) -> Result<LanguageRange, LanguageRangeError> {
        let range = ExtendedRange::try_from(text).map_err(|rejected| LanguageRangeError::Malformed(rejected.error()))?;
        if range.as_str() == LONE_WILDCARD {
            return Err(LanguageRangeError::LoneWildcard);
        }
        if !range.has_wildcard() {
            return Err(LanguageRangeError::NoWildcard);
        }
        Ok(LanguageRange(range))
    }

    /// The range as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether the range matches `tag` under RFC 4647 section 3.3.2 extended
    /// filtering.
    #[must_use]
    pub fn matches<T: AsRef<str>>(&self, tag: &LanguageTag<T>) -> bool {
        self.0.matches(tag)
    }
}

#[cfg(test)]
mod tests {
    use crate::filter::language_range::{LanguageRange, LanguageRangeError};
    use endonym::{range::ParseErrorKind, tag::LanguageTag};
    use pretty_assertions::assert_eq;

    fn range(text: &str) -> LanguageRange {
        LanguageRange::new(text.to_owned()).expect("a wildcard range")
    }

    fn admits(written: &str, tag: &str) -> bool {
        range(written).matches(&LanguageTag::try_from(tag).expect("a valid tag"))
    }

    #[test]
    fn a_wildcard_range_parses_in_every_position() {
        for written in ["de-*-DE", "*-GB", "en-*", "*-*", "de-*-DE-1996"] {
            assert_eq!(range(written).to_string(), written);
        }
    }

    #[test]
    fn a_text_outside_the_extended_range_grammar_is_refused() {
        for (written, defect) in [
            ("e*", ParseErrorKind::InvalidCharacter('*')),
            ("de1-*", ParseErrorKind::DigitInFirstSubtag),
            ("toolongsub-*", ParseErrorKind::SubtagTooLong),
            ("de-*-", ParseErrorKind::EmptySubtag),
            ("de--*", ParseErrorKind::EmptySubtag),
            ("de-*x", ParseErrorKind::InvalidCharacter('*')),
        ] {
            assert!(
                matches!(LanguageRange::new(written.to_owned()), Err(LanguageRangeError::Malformed(error)) if error.kind() == defect),
                "{written}"
            );
        }
        assert_eq!(LanguageRange::new("en-GB".to_owned()), Err(LanguageRangeError::NoWildcard));
        assert_eq!(LanguageRange::new("*".to_owned()), Err(LanguageRangeError::LoneWildcard));
    }

    /// RFC 4647 section 3.3.2: `de-*-DE` against the tags the section lists.
    #[test]
    fn extended_filtering_follows_the_rfc_4647_examples() {
        for tag in ["de-DE", "de-de", "de-Latn-DE", "de-Latf-DE", "de-DE-x-goethe", "de-Latn-DE-1996", "de-Deva-DE"] {
            assert!(admits("de-*-DE", tag), "de-*-DE admits {tag}");
        }
        for tag in ["de", "de-x-DE", "de-Deva"] {
            assert!(!admits("de-*-DE", tag), "de-*-DE refuses {tag}");
        }
    }

    #[test]
    fn a_wildcard_matches_any_subtag_and_a_trailing_wildcard_matches_none() {
        assert!(admits("*-GB", "en-GB"));
        assert!(!admits("*-GB", "en-US"));
        assert!(admits("en-*", "en"));
        assert!(admits("en-*", "en-GB"));
        assert!(!admits("en-*", "fr"));
    }

    /// RFC 4647 section 2: ranges that differ only in case are one range.
    #[test]
    fn ranges_compare_without_case() {
        assert_eq!(range("de-*-DE"), range("DE-*-de"));
    }
}
