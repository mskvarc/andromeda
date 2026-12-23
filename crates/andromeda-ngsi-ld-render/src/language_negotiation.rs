//! Clause 4.15 language negotiation over a `LanguageProperty`.
//!
//! When a request carries a `lang` filter, a `LanguageProperty` of an Entity is
//! not rendered as itself: clause 4.15 says the broker picks one entry from the
//! language map by RFC 4647 basic filtering and answers with a `Property`
//! carrying that entry plus a `lang` member naming the tag it chose. This
//! module picks the entry, of the map the property holds and, under
//! `showChanges`, of the one it held before; the entity renderers write the
//! `Property` from it.

use andromeda_http_headers::language::{LanguageFilter, LanguageRange};
use andromeda_ngsi_ld_model::attribute::language_property::{LanguageMap, LanguageMapKey, LanguageMapValue};
use endonym::tag::LanguageTag;

/// The language-map entry clause 4.15 answers a `LanguageProperty` with under
/// a `lang` filter: the entry the filter selects by RFC 4647 basic filtering,
/// or, when nothing matches, the unmatched-language default.
///
/// `None` only when the language map is empty, which has nothing to serve and
/// leaves the property as itself.
pub(crate) fn negotiated_entry<'a>(language_map: &'a LanguageMap, filter: &LanguageFilter) -> Option<NegotiatedEntry<'a>> {
    selected_entry(&language_entries(language_map), filter)
}

/// The entry the same filter selects of `language_map`, the map a property held
/// before a change that answers it in `answered`.
///
/// The filter's ranking decides as it does for the current map. Among the
/// entries it ranks alike, which clause 4.15 lets the broker choose from, the
/// one in `answered` comes first, so the two texts compare wherever they can. It
/// may be another than the property was answered with before the change.
pub(crate) fn previous_entry<'a>(language_map: &'a LanguageMap, filter: &LanguageFilter, answered: Option<&LanguageMapKey>) -> Option<NegotiatedEntry<'a>> {
    let mut available = language_entries(language_map);
    // The sort is stable: the other entries keep the order of the map.
    available.sort_by_key(|entry| answered != Some(entry.lang));
    selected_entry(&available, filter)
}

/// The entry `filter` selects of `available`, or the unmatched-language
/// default.
fn selected_entry<'a>(available: &[NegotiatedEntry<'a>], filter: &LanguageFilter) -> Option<NegotiatedEntry<'a>> {
    negotiate_entry(available, filter).or_else(|| unmatched_language_entry(available)).copied()
}

/// The entry served when no range of the filter matches: the `@none` default
/// when present, else a tagged entry. Clause 4.15 lets the broker default to any
/// supported language, and clause 5.7.2.5 makes it the `@none` entry if present.
fn unmatched_language_entry<'a, 'b>(available: &'b [NegotiatedEntry<'a>]) -> Option<&'b NegotiatedEntry<'a>> {
    available.iter().find(|entry| entry.tag().is_none()).or_else(|| available.first())
}

/// One entry of a language map: a candidate, and the one clause 4.15 selects.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NegotiatedEntry<'a> {
    /// The tag the entry is keyed by, or `@none`.
    pub(crate) lang: &'a LanguageMapKey,
    /// The text the entry carries.
    pub(crate) value: &'a LanguageMapValue,
}

impl<'a> NegotiatedEntry<'a> {
    /// The language tag the entry is keyed by; `None` for the `@none` default,
    /// which no range of a filter matches.
    const fn tag(&self) -> Option<&'a LanguageTag> {
        match self.lang {
            LanguageMapKey::None => None,
            LanguageMapKey::Tag(tag) => Some(tag),
        }
    }
}

/// The entry the wildcard range selects: a tagged one by preference, since
/// RFC 4647 `*` matches any language tag, else the `@none` default.
fn wildcard_entry<'a, 'b>(available: &'b [NegotiatedEntry<'a>]) -> Option<&'b NegotiatedEntry<'a>> {
    available.iter().find(|entry| entry.tag().is_some()).or_else(|| available.first())
}

/// The first entry whose tag `matches`.
fn tagged_entry<'a, 'b>(available: &'b [NegotiatedEntry<'a>], matches: impl Fn(&LanguageTag) -> bool) -> Option<&'b NegotiatedEntry<'a>> {
    available.iter().find(|entry| entry.tag().is_some_and(&matches))
}

/// Pick the language-map entry the filter selects, by RFC 4647 basic filtering
/// (section 3.3.1): the tag a range names wins over a longer tag it prefixes.
fn negotiate_entry<'a, 'b>(available: &'b [NegotiatedEntry<'a>], filter: &LanguageFilter) -> Option<&'b NegotiatedEntry<'a>> {
    filter.ordered().into_iter().find_map(|preference| {
        let range = preference.value();
        match range {
            LanguageRange::Wildcard => wildcard_entry(available),
            LanguageRange::Tag(_) => tagged_entry(available, |tag| range.exact_matches(tag)).or_else(|| tagged_entry(available, |tag| range.matches(tag))),
        }
    })
}

/// The language map read as a list of what is available to select from.
fn language_entries(language_map: &LanguageMap) -> Vec<NegotiatedEntry<'_>> {
    language_map.iter().map(|(lang, value)| NegotiatedEntry { lang, value }).collect()
}

#[cfg(test)]
mod tests {
    use crate::language_negotiation::{negotiated_entry, previous_entry};
    use andromeda_http_headers::language::LanguageFilter;
    use andromeda_ngsi_ld_model::attribute::language_property::{LanguageMap, LanguageMapKey};
    use sonic_rs::{Value, json};

    /// The language map `map` spells.
    fn language_map(map: &Value) -> LanguageMap {
        sonic_rs::from_value(map).expect("a language map")
    }

    /// A language filter parsed from a `lang` value.
    fn filter(raw: &str) -> LanguageFilter {
        LanguageFilter::parse(raw).expect("a valid language filter")
    }

    /// The text and the tag of the entry `lang` selects, as written.
    fn negotiated(map: &Value, lang: &str) -> (Value, Value) {
        let map = language_map(map);
        let entry = negotiated_entry(&map, &filter(lang)).expect("an entry is served");
        (
            sonic_rs::to_string(&entry.value)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the text writes"),
            sonic_rs::to_string(&entry.lang)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the tag writes"),
        )
    }

    #[test]
    fn a_matching_language_is_served_directly() {
        let (value, lang) = negotiated(&json!({"fr": "Grand Place", "en": "Great Square"}), "en");
        pretty_assertions::assert_eq!(value, "Great Square");
        pretty_assertions::assert_eq!(lang, "en");
    }

    #[test]
    fn no_matching_language_defaults_to_a_supported_one() {
        // Clause 4.15: with no @none entry, any supported language is served.
        let (value, lang) = negotiated(&json!({"fr": "Grand Place", "nl": "Grote Markt"}), "de");
        pretty_assertions::assert_eq!(value, "Grand Place");
        pretty_assertions::assert_eq!(lang, "fr");
    }

    /// RFC 4647 section 3.3.1: a range matches a longer tag it is a prefix of.
    #[test]
    fn a_range_matches_a_longer_tag_it_prefixes() {
        let (value, lang) = negotiated(&json!({"fr-CA-1994": "quebecois"}), "fr-CA");
        pretty_assertions::assert_eq!(value, "quebecois");
        pretty_assertions::assert_eq!(lang, "fr-CA-1994");
    }

    #[test]
    fn the_tag_a_range_names_wins_over_a_longer_tag_whatever_the_order() {
        let (value, lang) = negotiated(&json!({"fr-CA": "quebecois", "FR": "francais"}), "fr");
        pretty_assertions::assert_eq!(value, "francais");
        pretty_assertions::assert_eq!(lang, "FR");
    }

    #[test]
    fn a_range_matches_no_tag_that_only_shares_its_letters() {
        let (value, lang) = negotiated(&json!({"fra": "francais", "@none": "x"}), "fr");
        pretty_assertions::assert_eq!(value, "x");
        pretty_assertions::assert_eq!(lang, "@none");
    }

    #[test]
    fn no_match_defaults_to_the_none_entry_when_only_it_is_present() {
        let (value, lang) = negotiated(&json!({"@none": "untagged"}), "de");
        pretty_assertions::assert_eq!(value, "untagged");
        pretty_assertions::assert_eq!(lang, "@none");
    }

    /// Clause 5.7.2.5: with no match, the `@none` default is chosen if present.
    #[test]
    fn no_match_prefers_the_none_entry_over_a_tagged_one() {
        let (value, lang) = negotiated(&json!({"en": "red", "@none": "x"}), "de");
        pretty_assertions::assert_eq!(value, "x");
        pretty_assertions::assert_eq!(lang, "@none");
    }

    /// RFC 4647 `*` matches any language tag, so a tagged entry wins over `@none`.
    #[test]
    fn the_wildcard_prefers_a_tagged_entry_over_the_none_entry() {
        let (value, lang) = negotiated(&json!({"@none": "x", "en": "red"}), "*");
        pretty_assertions::assert_eq!(value, "red");
        pretty_assertions::assert_eq!(lang, "en");
    }

    /// The tag of the entry `lang` selects of the previous map `map` for a
    /// property answered in `answered`.
    fn previous(map: &Value, lang: &str, answered: &str) -> String {
        let answered = LanguageMapKey::Tag(answered.parse().expect("a language tag"));
        let map = language_map(map);
        let entry = previous_entry(&map, &filter(lang), Some(&answered)).expect("an entry is served");
        entry.lang.as_str().to_owned()
    }

    #[test]
    fn a_previous_map_is_read_by_the_ranking_of_the_filter() {
        let map = json!({"en": "north", "nl": "noord"});
        pretty_assertions::assert_eq!(previous(&map, "nl", "en"), "nl");
        pretty_assertions::assert_eq!(previous(&map, "nl;q=0.5,en", "nl"), "en");
    }

    /// Clause 4.15 lets any language answer a wildcard and an unmatched filter,
    /// and RFC 4647 section 3.3.1 lets a range match several tags: the language
    /// the current text is in is chosen among them.
    #[test]
    fn a_previous_map_answers_in_the_current_language_where_the_filter_leaves_the_choice() {
        let map = json!({"en": "north", "nl": "noord"});
        for lang in ["*", "de"] {
            pretty_assertions::assert_eq!(previous(&map, lang, "nl"), "nl", "{lang}");
        }
        pretty_assertions::assert_eq!(previous(&json!({"fr-BE": "nord", "fr-CA": "nord"}), "fr", "fr-CA"), "fr-CA");
        pretty_assertions::assert_eq!(previous(&map, "*", "fr"), "en");
    }

    /// Clause 5.7.2.5: the `@none` default answers an unmatched filter before
    /// any tagged entry, in the previous map as in the current one.
    #[test]
    fn a_previous_default_entry_answers_an_unmatched_filter() {
        pretty_assertions::assert_eq!(previous(&json!({"nl": "noord", "@none": "N"}), "de", "nl"), "@none");
    }
}
