//! Language negotiation over BCP 47 ranges (clause 5.7.2.5).
//!
//! The same value reaches the broker four ways: the `lang` query parameter of
//! clause 4.15, the `lang` member of a Query (Table 5.2.23-1) and of a
//! Subscription (Table 5.2.12-1), and, under the `accept_language` extension,
//! `Accept-Language` itself. Every one spells it with the `Accept-Language`
//! syntax of RFC 9110 section 12.5.4, so the grammar and its rendering are
//! owned here rather than by any carrier.

use crate::quality::{Quality, QualityParseError, QualityValue};
use endonym::{
    range::BasicRange,
    tag::{LanguageTag, ParseError},
};
use http::{
    HeaderValue,
    header::{InvalidHeaderValue, ToStrError},
};
use serde_with::{DeserializeFromStr, SerializeDisplay};
use std::{cmp::Reverse, fmt, str::FromStr};
use thiserror::Error;

/// A language preference: either a wildcard or a typed BCP 47 language tag.
///
/// Clause 4.15 writes the filter as `lang = langtag`, the RFC 5646 production,
/// in the list syntax of RFC 3282, which adds `*`. A range is therefore a
/// well-formed tag or `*`, and never one of the RFC 4647 basic ranges no tag
/// spells, such as `de-a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageRange {
    /// Wildcard `*`, matching any available language.
    Wildcard,
    /// A validated BCP 47 language tag.
    Tag(LanguageTag),
}

impl LanguageRange {
    /// Parse a language range: either `"*"` or a valid BCP 47 tag.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageFilterError::InvalidLanguageTag`] if the input is
    /// neither `"*"` nor a valid BCP 47 tag.
    pub fn parse(raw: &str) -> Result<LanguageRange, LanguageFilterError> {
        if raw == "*" {
            return Ok(LanguageRange::Wildcard);
        }

        let tag = raw.parse::<LanguageTag>().map_err(LanguageFilterError::InvalidLanguageTag)?;

        Ok(LanguageRange::Tag(tag))
    }

    /// Parse one preference segment, such as `"fr;q=0.9"`.
    ///
    /// A range followed by an optional `;q=` quality parameter. Anything other
    /// than `q` is rejected rather than ignored, because a parameter this
    /// server does not understand may change what the client meant.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageFilterError`] if the segment is empty, the language
    /// tag is invalid, or the quality parameter is malformed.
    pub fn parse_ranked(raw: &str) -> Result<QualityValue<LanguageRange>, LanguageFilterError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LanguageFilterError::EmptyPreference);
        }

        let mut segments = trimmed.split(';');
        let range = LanguageRange::parse(segments.next().ok_or(LanguageFilterError::EmptyPreference)?.trim())?;
        let mut quality = Quality::default();

        for parameter in segments {
            let parameter = parameter.trim();
            if parameter.is_empty() {
                return Err(LanguageFilterError::MalformedParameter);
            }

            let (name, value) = parameter.split_once('=').ok_or(LanguageFilterError::MalformedParameter)?;

            if name.trim() != "q" {
                return Err(LanguageFilterError::UnsupportedParameter);
            }

            quality = Quality::parse_decimal(value.trim()).map_err(LanguageFilterError::InvalidQuality)?;
        }

        Ok(QualityValue::new(range, quality))
    }

    /// Case-insensitive exact match against an available tag.
    ///
    /// A wildcard matches any tag; a tag range matches only an equal tag,
    /// case-insensitively per BCP 47.
    #[must_use]
    pub fn exact_matches<T: AsRef<str>>(&self, available: &LanguageTag<T>) -> bool {
        match self {
            LanguageRange::Wildcard => true,
            LanguageRange::Tag(requested) => requested == available,
        }
    }

    /// Whether this range matches `available` under RFC 4647 section 3.3.1
    /// basic filtering: a wildcard matches any tag, and a tag matches itself
    /// and every longer tag it is a prefix of, subtag by subtag.
    #[must_use]
    pub fn matches<T: AsRef<str>>(&self, available: &LanguageTag<T>) -> bool {
        match self {
            LanguageRange::Wildcard => true,
            LanguageRange::Tag(requested) => BasicRange::from(requested.as_borrowed()).matches(available),
        }
    }
}

impl fmt::Display for LanguageRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LanguageRange::Wildcard => f.write_str("*"),
            LanguageRange::Tag(tag) => fmt::Display::fmt(tag, f),
        }
    }
}

/// A non-empty, quality-ranked list of language ranges.
///
/// Non-emptiness is the type's invariant rather than a caller's obligation:
/// every constructor rejects an empty list, so a filter that exists always has
/// something to negotiate against. A filter serializes as the clause 4.15
/// string it renders as, and deserializes from that string.
#[derive(Debug, Clone, PartialEq, Eq, SerializeDisplay, DeserializeFromStr)]
pub struct LanguageFilter {
    /// The ranges as written, in wire order; never empty.
    preferences: Vec<QualityValue<LanguageRange>>,
}

impl LanguageFilter {
    /// Parse a comma-separated preference list (clause 4.15).
    ///
    /// # Errors
    ///
    /// Returns [`LanguageFilterError`] if the input is empty, contains invalid
    /// language tags, or has malformed quality parameters.
    pub fn parse(raw: &str) -> Result<LanguageFilter, LanguageFilterError> {
        LanguageFilter::new(raw.split(',').map(LanguageRange::parse_ranked).collect::<Result<Vec<_>, _>>()?)
    }

    /// Read the preference list a header spells with the `Accept-Language`
    /// syntax, across every line it was sent on.
    ///
    /// Empty list elements are skipped, as RFC 9110 section 5.6.1 requires of
    /// a list recipient, so a header naming no language is `Ok(None)`: it
    /// states no preference rather than an invalid one.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageFilterError::NotVisibleText`] for a value that is not
    /// visible ASCII, and the error of the first element that is not a
    /// language range with an optional weight.
    pub fn from_header_values<'i, I>(values: I) -> Result<Option<LanguageFilter>, LanguageFilterError>
    where
        I: IntoIterator<Item = &'i HeaderValue>,
    {
        let mut preferences = Vec::new();
        for value in values {
            let raw = value.to_str().map_err(LanguageFilterError::NotVisibleText)?;
            for element in raw.split(',').map(str::trim).filter(|element| !element.is_empty()) {
                preferences.push(LanguageRange::parse_ranked(element)?);
            }
        }
        Ok((!preferences.is_empty()).then_some(LanguageFilter { preferences }))
    }

    /// The preferences as one header value in the `Accept-Language` syntax,
    /// in wire order.
    ///
    /// # Errors
    ///
    /// Returns the [`InvalidHeaderValue`] of a rendering that is no header
    /// value, which a filter built from validated tags never produces.
    pub fn to_header_value(&self) -> Result<HeaderValue, InvalidHeaderValue> {
        HeaderValue::from_str(&self.to_string())
    }

    /// Build a filter from already-parsed preferences.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageFilterError::Empty`] if the preference list is empty.
    pub fn new(preferences: Vec<QualityValue<LanguageRange>>) -> Result<LanguageFilter, LanguageFilterError> {
        if preferences.is_empty() {
            return Err(LanguageFilterError::Empty);
        }
        Ok(LanguageFilter { preferences })
    }

    /// The preferences as written, in wire order.
    #[must_use]
    pub fn preferences(&self) -> &[QualityValue<LanguageRange>] {
        &self.preferences
    }

    /// The preferences by descending quality, ties broken by wire order.
    ///
    /// Zero-quality preferences are excluded: RFC 9110 gives `q=0` the meaning
    /// "not acceptable", so a language named that way must not be selected.
    #[must_use]
    pub fn ordered(&self) -> Vec<&QualityValue<LanguageRange>> {
        let mut preferences = self
            .preferences
            .iter()
            .enumerate()
            .filter(|(_, preference)| preference.quality().value() > 0)
            .collect::<Vec<_>>();
        preferences.sort_by_key(|(ordinal, preference)| (Reverse(preference.quality()), *ordinal));
        preferences.into_iter().map(|(_, preference)| preference).collect()
    }
}

// The rendering joins a variable-length list, which no derive's format string
// expresses. It is the form clause 4.15 writes its examples in: the ranges in
// wire order, comma-separated, each weight written as `;q=` without spaces.
impl fmt::Display for LanguageFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut preferences = self.preferences.iter();
        if let Some(first) = preferences.next() {
            fmt::Display::fmt(first, f)?;
        }
        preferences.try_for_each(|preference| write!(f, ",{preference}"))
    }
}

// Parsing lives in `LanguageFilter::parse`; this adapter exists because the
// serde derive reads the filter through `FromStr`.
impl FromStr for LanguageFilter {
    type Err = LanguageFilterError;

    fn from_str(raw: &str) -> Result<LanguageFilter, LanguageFilterError> {
        LanguageFilter::parse(raw)
    }
}

/// Typed parse errors for a language filter.
///
/// The text names no carrier: the query parameter, the Query and Subscription
/// members and `Accept-Language` each refuse the filter under their own name.
#[derive(Debug, Error)]
pub enum LanguageFilterError {
    /// The preference list was empty.
    #[error("a language filter cannot be empty")]
    Empty,
    /// One of the comma-delimited preferences was empty.
    #[error("a language filter contains an empty language preference")]
    EmptyPreference,
    /// A parameter segment is empty or not a `name=value` pair.
    #[error("a language preference parameter is not a name=value pair")]
    MalformedParameter,
    /// A parameter other than `q` was provided.
    #[error("a language preference accepts only the q parameter")]
    UnsupportedParameter,
    /// A `q` value was syntactically invalid.
    #[error("invalid language preference quality value")]
    InvalidQuality(#[source] QualityParseError),
    /// A language tag was invalid.
    #[error("invalid language tag")]
    InvalidLanguageTag(#[source] ParseError),
    /// A header carrying the list is not visible ASCII text.
    #[error("a language preference header is not visible ASCII text")]
    NotVisibleText(#[source] ToStrError),
}

#[cfg(test)]
mod tests {
    use crate::{
        language::{LanguageFilter, LanguageFilterError, LanguageRange},
        quality::{Quality, QualityParseError, QualityValue},
    };
    use endonym::tag::LanguageTag;
    use http::HeaderValue;

    fn range(raw: &str) -> LanguageRange {
        LanguageRange::Tag(raw.parse().expect("valid tag"))
    }

    fn tag(raw: &str) -> LanguageTag<&str> {
        LanguageTag::try_from(raw).expect("valid tag")
    }

    fn ranked(range: LanguageRange, quality: u16) -> QualityValue<LanguageRange> {
        QualityValue::new(range, Quality::new(quality).expect("in range"))
    }

    #[test]
    fn a_wildcard_matches_any_tag() {
        assert!(LanguageRange::Wildcard.exact_matches(&tag("fr")));
        assert!(LanguageRange::Wildcard.exact_matches(&tag("en-US")));
        assert!(LanguageRange::Wildcard.matches(&tag("fr")));
    }

    #[test]
    fn an_exact_match_ignores_case_but_not_subtags() {
        assert!(range("fr-CA").exact_matches(&tag("fr-CA")));
        assert!(range("fr-CA").exact_matches(&tag("FR-ca")));
        assert!(!range("fr").exact_matches(&tag("fr-CA")));
    }

    /// RFC 4647 section 3.3.1: a range matches the tags it is a prefix of,
    /// subtag by subtag.
    #[test]
    fn basic_filtering_matches_the_tag_and_the_longer_tags_it_prefixes() {
        assert!(range("fr").matches(&tag("fr")));
        assert!(range("fr").matches(&tag("FR-ca")));
        assert!(!range("fr").matches(&tag("fra")));
        assert!(!range("fr").matches(&tag("de")));
        assert!(!range("fr-CA").matches(&tag("fr")));
    }

    #[test]
    fn ordering_is_by_descending_quality_then_wire_order() {
        let filter = LanguageFilter::new(vec![
            ranked(range("fr-CH"), 1000),
            ranked(range("fr"), 900),
            ranked(range("en"), 800),
            ranked(LanguageRange::Wildcard, 500),
        ])
        .expect("non-empty");

        let ordered = filter.ordered();
        let rendered: Vec<String> = ordered.iter().map(|preference| preference.value().to_string()).collect();
        pretty_assertions::assert_eq!(rendered, vec!["fr-CH", "fr", "en", "*"]);
    }

    #[test]
    fn equal_quality_preserves_the_order_written() {
        let filter = LanguageFilter::new(vec![ranked(range("de"), 1000), ranked(range("en"), 1000), ranked(range("fr"), 1000)]).expect("non-empty");

        let rendered: Vec<String> = filter.ordered().iter().map(|preference| preference.value().to_string()).collect();
        pretty_assertions::assert_eq!(rendered, vec!["de", "en", "fr"]);
    }

    #[test]
    fn a_zero_quality_preference_is_not_offered() {
        let filter = LanguageFilter::new(vec![ranked(range("de"), 0), ranked(range("en"), 800)]).expect("non-empty");

        let ordered = filter.ordered();
        pretty_assertions::assert_eq!(ordered.len(), 1);
        pretty_assertions::assert_eq!(ordered[0].value().to_string(), "en");
        pretty_assertions::assert_eq!(filter.preferences().len(), 2);
    }

    #[test]
    fn an_empty_preference_list_is_not_a_filter() {
        assert!(matches!(LanguageFilter::new(vec![]), Err(LanguageFilterError::Empty)));
    }

    #[test]
    fn a_single_tag_parses_at_the_default_quality() {
        let filter = LanguageFilter::parse("fr").expect("valid");
        pretty_assertions::assert_eq!(filter.preferences().len(), 1);
        pretty_assertions::assert_eq!(filter.preferences()[0].value().to_string(), "fr");
        pretty_assertions::assert_eq!(filter.preferences()[0].quality(), Quality::MAX);
    }

    #[test]
    fn a_ranked_list_parses_in_wire_order() {
        let filter = LanguageFilter::parse("fr-CH,fr;q=0.9,en;q=0.8,*;q=0.5").expect("valid");
        let rendered: Vec<String> = filter.ordered().iter().map(|preference| preference.value().to_string()).collect();
        pretty_assertions::assert_eq!(rendered, vec!["fr-CH", "fr", "en", "*"]);
    }

    #[test]
    fn an_empty_segment_is_rejected_rather_than_skipped() {
        assert!(matches!(LanguageFilter::parse(""), Err(LanguageFilterError::EmptyPreference)));
        assert!(matches!(LanguageFilter::parse("fr,,en"), Err(LanguageFilterError::EmptyPreference)));
    }

    #[test]
    fn a_malformed_quality_parameter_is_rejected() {
        assert!(matches!(
            LanguageFilter::parse("fr;q=1.1"),
            Err(LanguageFilterError::InvalidQuality(QualityParseError::AboveOne))
        ));
        assert!(matches!(LanguageFilter::parse("fr;q"), Err(LanguageFilterError::MalformedParameter)));
        assert!(matches!(LanguageFilter::parse("fr;"), Err(LanguageFilterError::MalformedParameter)));
    }

    #[test]
    fn a_parameter_other_than_quality_is_rejected() {
        assert!(matches!(LanguageFilter::parse("fr;level=1"), Err(LanguageFilterError::UnsupportedParameter)));
    }

    fn header_values(lines: &[&'static str]) -> Vec<HeaderValue> {
        lines.iter().map(|line| HeaderValue::from_static(line)).collect()
    }

    #[test]
    fn a_header_list_is_read_across_every_line_in_wire_order() {
        let filter = LanguageFilter::from_header_values(&header_values(&["fr-CH, fr;q=0.9", "en;q=0.8, *;q=0.5"]))
            .expect("valid")
            .expect("a preference");
        let rendered: Vec<String> = filter.preferences().iter().map(|preference| preference.value().to_string()).collect();
        pretty_assertions::assert_eq!(rendered, vec!["fr-CH", "fr", "en", "*"]);
    }

    #[test]
    fn a_header_list_skips_empty_elements() {
        let filter = LanguageFilter::from_header_values(&header_values(&[" , fr ,, en;q=0.5 ,"]))
            .expect("valid")
            .expect("a preference");
        pretty_assertions::assert_eq!(filter.preferences().len(), 2);
    }

    #[test]
    fn a_header_list_naming_no_language_states_no_preference() {
        assert!(LanguageFilter::from_header_values(&header_values(&[""])).expect("valid").is_none());
        assert!(LanguageFilter::from_header_values(&header_values(&[" , "])).expect("valid").is_none());
        assert!(LanguageFilter::from_header_values(&[]).expect("valid").is_none());
    }

    #[test]
    fn a_header_list_with_an_invalid_element_is_rejected() {
        assert!(matches!(
            LanguageFilter::from_header_values(&header_values(&["fr, en_US"])),
            Err(LanguageFilterError::InvalidLanguageTag(_))
        ));
        assert!(matches!(
            LanguageFilter::from_header_values(&header_values(&["fr;level=1"])),
            Err(LanguageFilterError::UnsupportedParameter)
        ));
    }

    #[test]
    fn a_header_value_that_is_not_visible_text_is_rejected() {
        let value = HeaderValue::from_bytes(b"fr\xe9").expect("an opaque header value");
        assert!(matches!(
            LanguageFilter::from_header_values([&value]),
            Err(LanguageFilterError::NotVisibleText(_))
        ));
    }

    #[test]
    fn the_header_value_lists_the_preferences_in_wire_order() {
        let filter = LanguageFilter::parse("en;q=0.5,fr,*;q=0.1").expect("valid");
        pretty_assertions::assert_eq!(filter.to_header_value().expect("a header value"), "en;q=0.5,fr,*;q=0.1");
    }

    /// Clause 4.15 EXAMPLE 4 renders back as written, and spaces around the
    /// separators are dropped.
    #[test]
    fn a_filter_renders_as_clause_4_15_writes_it() {
        for (written, rendered) in [
            ("fr-CH,fr;q=0.9,en;q=0.8,*;q=0.5", "fr-CH,fr;q=0.9,en;q=0.8,*;q=0.5"),
            ("fr-CH, fr; q=0.9", "fr-CH,fr;q=0.9"),
            ("de", "de"),
        ] {
            pretty_assertions::assert_eq!(LanguageFilter::parse(written).expect("valid").to_string(), rendered);
        }
    }

    /// A Query or Subscription member holds the filter as the string it
    /// renders as, and reads a ranked list as the query parameter does.
    #[test]
    fn a_filter_serializes_as_its_string_and_deserializes_from_it() {
        let filter: LanguageFilter = sonic_rs::from_str(r#""fr-CH,fr;q=0.9,*;q=0.5""#).expect("a ranked filter");
        pretty_assertions::assert_eq!(filter.preferences().len(), 3);
        pretty_assertions::assert_eq!(sonic_rs::to_string(&filter).expect("writes"), r#""fr-CH,fr;q=0.9,*;q=0.5""#);
        assert!(sonic_rs::from_str::<LanguageFilter>(r#""not_a_language""#).is_err());
        assert!(sonic_rs::from_str::<LanguageFilter>(r#""""#).is_err());
    }

    #[test]
    fn an_invalid_language_tag_is_rejected() {
        assert!(matches!(LanguageFilter::parse("123"), Err(LanguageFilterError::InvalidLanguageTag(_))));
    }

    /// Clause 4.15 takes RFC 5646 tags, so an RFC 4647 basic range that no
    /// tag spells is no preference.
    #[test]
    fn a_basic_range_that_is_no_language_tag_is_rejected() {
        for written in ["de-a", "en-GB-a-b", "*-CH"] {
            assert!(
                matches!(LanguageFilter::parse(written), Err(LanguageFilterError::InvalidLanguageTag(_))),
                "{written}"
            );
        }
    }
}
