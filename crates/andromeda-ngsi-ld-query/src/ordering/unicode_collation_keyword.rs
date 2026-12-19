//! The collation keywords of the Unicode locale extension (RFC 6067).
//!
//! Clauses 5.7.2.4 and 5.7.4.4 make a preferred collation that "does not conform to a valid ICU collation (see IETF RFC 6067)" `BadRequestData`. RFC 6067 defines the `-u-` extension as attributes followed by keywords (a two-character key and the types after it), both registered in the Unicode locale extension registry, so a key or type outside that registry states no collation preference.
//!
//! Only keys whose registered types are a closed list are decided here. The reordering key `kr` and the deprecated `vt` take open-ended sequences that ICU refuses outright when unusable, so restating those sets would only risk a stale copy refusing a valid request.

use endonym::{
    extension::{Key, Keyword, UnicodeParseError},
    subtag::ExtensionSubtag,
    tag::LanguageTag,
};
use strum::{Display, IntoStaticStr};

/// The types RFC 6067 registers for the boolean collation keys.
///
/// A key written with no type at all selects `true`. The registry's `yes` alias
/// for `true` is spelled here beside it; its `no` alias for `false` is not,
/// because RFC 6067 fixes a type at three to eight characters and `no` is two,
/// so a tag spelling it declares a second keyword key rather than a type.
const BOOLEAN_TYPES: &[&str] = &["true", "false", "yes"];

/// A collation key of the Unicode locale extension, spelled as RFC 6067
/// registers it.
#[derive(Clone, Copy, Debug, Display, Eq, IntoStaticStr, PartialEq)]
#[strum(serialize_all = "lowercase")]
pub enum CollationKeyword {
    /// Collation type.
    Co,
    /// Alternate handling.
    Ka,
    /// Backward second level.
    Kb,
    /// Case level.
    Kc,
    /// Case first.
    Kf,
    /// Hiragana quaternary.
    Kh,
    /// Normalisation.
    Kk,
    /// Numeric ordering.
    Kn,
    /// Reordering.
    Kr,
    /// Strength.
    Ks,
    /// Maximum variable.
    Kv,
    /// Variable top.
    Vt,
}

/// One collation key of the Unicode locale extension and the types it admits.
struct CollationKey {
    /// The two-character key.
    key: CollationKeyword,
    /// The registered types, or `None` where the registry admits an open-ended sequence that ICU itself refuses when unusable.
    types: Option<&'static [&'static str]>,
}

/// The collation keys of the Unicode extension registry that RFC 6067 governs.
///
/// The type lists carry the registry's aliases beside its canonical names (`ks` accepts `primary` for `level1`) because a client may spell either and ICU canonicalises one to the other. Aliases longer than eight characters (`secondary`, `quaternary`, `identical`) are absent: BCP 47 caps a subtag at eight, so such a tag never parses.
const COLLATION_KEYS: [CollationKey; 12] = [
    CollationKey {
        key: CollationKeyword::Co,
        types: Some(&[
            "big5han", "compat", "dict", "direct", "ducet", "emoji", "eor", "gb2312", "phonebk", "phonetic", "pinyin", "reformed", "search", "searchjl",
            "standard", "stroke", "trad", "unihan", "zhuyin",
        ]),
    },
    CollationKey {
        key: CollationKeyword::Ka,
        types: Some(&["noignore", "shifted"]),
    },
    CollationKey {
        key: CollationKeyword::Kb,
        types: Some(BOOLEAN_TYPES),
    },
    CollationKey {
        key: CollationKeyword::Kc,
        types: Some(BOOLEAN_TYPES),
    },
    CollationKey {
        key: CollationKeyword::Kf,
        types: Some(&["upper", "lower", "false"]),
    },
    CollationKey {
        key: CollationKeyword::Kh,
        types: Some(BOOLEAN_TYPES),
    },
    CollationKey {
        key: CollationKeyword::Kk,
        types: Some(BOOLEAN_TYPES),
    },
    CollationKey {
        key: CollationKeyword::Kn,
        types: Some(BOOLEAN_TYPES),
    },
    CollationKey {
        key: CollationKeyword::Kr,
        types: None,
    },
    CollationKey {
        key: CollationKeyword::Ks,
        types: Some(&["level1", "level2", "level3", "level4", "identic", "primary", "tertiary"]),
    },
    CollationKey {
        key: CollationKeyword::Kv,
        types: Some(&["space", "punct", "symbol", "currency"]),
    },
    CollationKey {
        key: CollationKeyword::Vt,
        types: None,
    },
];

/// The registry entry for `key`, if it names a collation setting.
fn collation_key(key: Key) -> Option<&'static CollationKey> {
    COLLATION_KEYS.iter().find(|entry| key == <&'static str>::from(entry.key))
}

/// What the Unicode extension of a tag says that RFC 6067 does not register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnregisteredKeyword {
    /// A keyword key that names no collation setting (a numbering system or calendar, say).
    Key(Key),
    /// A collation key carrying a type the registry does not list. ICU silently falls back to the key's default for it, so the request would be answered in an order it did not ask for.
    Type {
        /// The collation key the type was written under.
        key: CollationKeyword,
        /// The type the registry does not list.
        value: ExtensionSubtag,
    },
}

/// The first thing `tag`'s Unicode extension declares that RFC 6067 does not register, if any.
///
/// Attributes carry no collation setting, so only the keywords are read: each key, and the types written after it. A key written with no type selects `true`.
///
/// # Errors
///
/// Returns the [`UnicodeParseError`] of a `-u-` extension outside the RFC 6067 grammar, such as one holding a two-character subtag that is no key.
pub fn unregistered_collation_keyword<S: AsRef<str>>(tag: &LanguageTag<S>) -> Result<Option<UnregisteredKeyword>, UnicodeParseError> {
    Ok(tag.unicode_extension()?.and_then(|unicode| unicode.keywords().find_map(unregistered_in)))
}

/// What `keyword` declares that RFC 6067 does not register, if anything.
fn unregistered_in(keyword: Keyword<'_>) -> Option<UnregisteredKeyword> {
    let Some(entry) = collation_key(keyword.key()) else {
        return Some(UnregisteredKeyword::Key(keyword.key()));
    };
    let types = entry.types?;
    keyword
        .types()
        .find(|written| !types.iter().any(|registered| written.as_str().eq_ignore_ascii_case(registered)))
        .map(|value| UnregisteredKeyword::Type { key: entry.key, value })
}

#[cfg(test)]
mod tests {
    use crate::ordering::unicode_collation_keyword::{CollationKeyword, UnregisteredKeyword, unregistered_collation_keyword};
    use endonym::{extension::UnicodeParseErrorKind, tag::LanguageTag};

    fn unregistered(text: &str) -> Option<UnregisteredKeyword> {
        unregistered_collation_keyword(&LanguageTag::try_from(text).expect("a language tag")).expect("a well-formed -u- extension")
    }

    fn is_key(found: Option<UnregisteredKeyword>, key: &str) -> bool {
        matches!(found, Some(UnregisteredKeyword::Key(found)) if found == key)
    }

    fn is_type(found: Option<UnregisteredKeyword>, key: CollationKeyword, value: &str) -> bool {
        matches!(found, Some(UnregisteredKeyword::Type { key: found_key, value: found }) if found_key == key && found == value)
    }

    /// Clause 4.23.3 EXAMPLE 6 and EXAMPLE 7 are the two collations the
    /// specification demonstrates the parameter with.
    #[test]
    fn the_collations_the_specification_gives_as_examples_declare_only_registered_keywords() {
        for example in ["und-u-ks-identic", "de-u-co-phonebk", "und-x-icu", "de-DE"] {
            pretty_assertions::assert_eq!(unregistered(example), None, "{example}");
        }
    }

    /// A numbering system or calendar key states no collation preference.
    #[test]
    fn a_keyword_key_that_is_not_a_collation_setting_is_reported() {
        assert!(is_key(unregistered("de-u-nu-latn"), "nu"));
        assert!(is_key(unregistered("de-u-ca-buddhist"), "ca"));
    }

    /// ICU silently substitutes the key's default for an unregistered type, so the tag has to be refused here.
    #[test]
    fn a_collation_key_carrying_an_unregistered_type_is_reported() {
        assert!(is_type(unregistered("de-u-co-nonsense"), CollationKeyword::Co, "nonsense"));
        assert!(is_type(unregistered("de-u-ks-zzz"), CollationKeyword::Ks, "zzz"));
    }

    /// The registry's aliases are types too: `primary` names `level1` and `yes` names `true`.
    #[test]
    fn the_registry_aliases_are_admitted_beside_the_canonical_type_names() {
        for accepted in ["de-u-ks-primary", "de-u-ks-tertiary", "de-u-kn-yes", "de-u-kn-true", "de-u-kf-false"] {
            pretty_assertions::assert_eq!(unregistered(accepted), None, "{accepted}");
        }
    }

    /// RFC 6067 fixes a type at three to eight characters, so the two-character `no` alias for `false` cannot be spelled as one and reads as a second key.
    #[test]
    fn a_two_character_alias_is_read_as_a_key_because_no_type_is_that_short() {
        assert!(is_key(unregistered("de-u-kf-no"), "no"));
    }

    /// A boolean key written with no type at all selects `true`, which the
    /// registry admits.
    #[test]
    fn a_boolean_key_written_without_a_type_is_admitted() {
        pretty_assertions::assert_eq!(unregistered("de-u-kn"), None);
    }

    /// `kr` and `vt` are open-ended sequences, not closed lists.
    #[test]
    fn the_open_ended_keys_admit_their_sequences() {
        for accepted in ["de-u-kr-latn-digit", "de-u-kr-grek", "de-u-vt-0020"] {
            pretty_assertions::assert_eq!(unregistered(accepted), None, "{accepted}");
        }
    }

    /// BCP 47 subtags are case-insensitive.
    #[test]
    fn keys_and_types_are_recognised_whatever_case_they_are_written_in() {
        pretty_assertions::assert_eq!(unregistered("de-U-CO-PHONEBK"), None);
    }

    /// A subtag before the first key is an extension attribute, not a type.
    #[test]
    fn an_extension_attribute_before_the_first_key_is_not_read_as_a_type() {
        pretty_assertions::assert_eq!(unregistered("de-u-attr-co-phonebk"), None);
    }

    /// A singleton closes the extension before it.
    #[test]
    fn a_later_extension_closes_the_unicode_one() {
        pretty_assertions::assert_eq!(unregistered("de-u-co-phonebk-x-private"), None);
    }

    /// A key is a letter or a digit followed by a letter, so a two-character subtag outside that shape stands where only a key can and is refused.
    #[test]
    fn a_two_character_subtag_that_is_no_key_is_refused() {
        let tag = LanguageTag::try_from("de-u-a1").expect("a language tag");
        let refused = unregistered_collation_keyword(&tag).expect_err("no key");
        pretty_assertions::assert_eq!(refused.kind(), UnicodeParseErrorKind::InvalidKey);
    }
}
