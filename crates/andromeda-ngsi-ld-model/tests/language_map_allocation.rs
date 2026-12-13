//! The allocations of writing a `LanguageProperty`'s language map and of
//! reading its keys: a map of 8 and of 16 language tags written into a text
//! with room for it, so the cost per key is pinned along with the fixed cost,
//! and the `@none` key and one language tag read from text.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it. A change that moves a count
//! updates its pinned figure in the same change.

use andromeda_ngsi_ld_model::attribute::language_property::{LanguageMap, LanguageMapKey};

/// The language tags of the smaller map.
const TAGS: usize = 8;

/// Allocations writing the language map of 8 and of 16 tags.
const LANGUAGE_MAP_WRITING_ALLOCATIONS: [u64; 2] = [0, 0];

/// Allocations reading the key `@none`, and the key `en`, whose tag holds its
/// own text.
const KEY_READING_ALLOCATIONS: [u64; 2] = [0, 1];

/// The text of a language map of `tags` entries, each under its own tag.
fn language_map_text(tags: usize) -> String {
    let entries = (0..tags).map(|index| format!(r#""x-tag{index}":"text""#)).collect::<Vec<_>>().join(",");
    format!("{{{entries}}}")
}

#[test]
fn writing_a_language_map_makes_the_pinned_allocations() {
    let counts = [TAGS, 2 * TAGS].map(|tags| {
        let text = language_map_text(tags);
        let map: LanguageMap = sonic_rs::from_str(&text).expect("a language map");
        let mut written = Vec::with_capacity(2 * text.len());
        let measured = allocation_counter::measure(|| sonic_rs::to_writer(&mut written, &map).expect("the map writes"));
        assert_eq!(written, text.as_bytes());
        measured.count_total
    });
    assert_eq!(counts, LANGUAGE_MAP_WRITING_ALLOCATIONS);
}

#[test]
fn reading_a_language_map_key_makes_the_pinned_allocations() {
    let counts = [
        (r#""@none""#, LanguageMapKey::None),
        (r#""en""#, LanguageMapKey::Tag("en".parse().expect("a tag"))),
    ]
    .map(|(text, expected)| {
        let mut key = None;
        let measured = allocation_counter::measure(|| key = Some(sonic_rs::from_str::<LanguageMapKey>(text).expect("a key")));
        assert_eq!(key, Some(expected));
        measured.count_total
    });
    assert_eq!(counts, KEY_READING_ALLOCATIONS);
}
