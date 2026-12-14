use crate::{
    compact_key_admission::{
        self,
        compact_key_error::CompactKeyError,
        member_name::{MemberNameReading, NameStanding, member_name_reading, screen_member_name},
    },
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
    written_json::WrittenJson,
};
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, PathSegment};
use jsonld_syntax::Keyword;
use sonic_rs::{Value, json};

/// The nested-value screening on the text `value` is written as, under the
/// Core `@context` alone.
fn screen_keys_in_nested_value(value: &Value) -> Result<(), CompactKeyError> {
    screened_under(value, ExpansionKeyTerms::core())
}

/// The nested-value screening on the text `value` is written as, its keys
/// read through `terms`.
fn screened_under(value: &Value, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    compact_key_admission::screen_keys_in_nested_value(WrittenJson::of(value).node(), terms)
}

/// The JSON Pointer a refusal names, for comparison against the expected one.
fn refused_path(error: &CompactKeyError) -> String {
    match error {
        CompactKeyError::KeywordFormKey { path }
        | CompactKeyError::EmptyKey { path }
        | CompactKeyError::EmptyType { path }
        | CompactKeyError::DroppedKeyword { path, .. }
        | CompactKeyError::NullMappedTerm { path }
        | CompactKeyError::EmptyMapEntry { path }
        | CompactKeyError::NoneLanguage { path }
        | CompactKeyError::DroppedSetIndex { path }
        | CompactKeyError::DroppedTopLevelList { path }
        | CompactKeyError::NullValue { path } => path.to_string(),
    }
}

/// The core terms, with `extra` recorded beside them.
fn core_and(extra: &[(&str, TermReading)]) -> ExpansionKeyTerms {
    let mut terms = ExpansionKeyTerms::core().clone();
    for (term, reading) in extra {
        terms.record(term, *reading);
    }
    terms
}

/// The keywords JSON-LD 1.1 expansion drops from a node object.
const DROPPED: [Keyword; 12] = [
    Keyword::Base,
    Keyword::Container,
    Keyword::Direction,
    Keyword::Import,
    Keyword::Json,
    Keyword::Language,
    Keyword::None,
    Keyword::Prefix,
    Keyword::Propagate,
    Keyword::Protected,
    Keyword::Version,
    Keyword::Vocab,
];

/// Clause 5.5.7, closing note: a `JsonProperty` "is designed to hold native
/// JSON values which are by definition not available for expansion and
/// compaction via an @context", so a key spelled `@context` inside a `json`
/// member is data, as is any other key there.
#[test]
fn any_key_inside_a_json_member_is_data_and_is_admitted() {
    let value =
        json!({"json": {"@context": {"anything": "at all"}, "nested": {"@context": "https://example.org/ctx.jsonld"}, "@foo": 1, "": {"type": ""}, "n": null}});
    assert!(screen_keys_in_nested_value(&value).is_ok());
}

/// The core context coerces `previousJson`, `contextSourceExtras` and
/// `problemDetails` to `@type: "@json"` exactly as it does `json`, so the
/// same exemption reaches all four at any depth.
#[test]
fn every_core_native_json_member_is_exempt_at_any_depth() {
    for member in ["json", "previousJson", "contextSourceExtras", "problemDetails"] {
        let value = json!({"outer": {member: {"@foo": {"": 1}, "@none": null}}});
        assert!(screen_keys_in_nested_value(&value).is_ok(), "{member}");
    }
}

/// JSON-LD 1.1 expansion ignores a key that has the form of a keyword
/// without being one, so the member would vanish (clause 4.6.4).
#[test]
fn a_keyword_form_key_is_refused_at_every_depth() {
    for (value, path) in [(json!({"@foo": "x", "name": "y"}), "/@foo"), (json!([{"a": {"@Bar": 1}}]), "/0/a/@Bar")] {
        let error = screen_keys_in_nested_value(&value).expect_err("a keyword-form key is refused");
        assert!(matches!(error, CompactKeyError::KeywordFormKey { .. }), "{error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path);
    }
}

/// A key starting with `@` that is no keyword form (it holds more than
/// letters) is an ordinary term expansion keeps.
#[test]
fn a_key_starting_with_an_at_sign_but_holding_more_than_letters_is_admitted() {
    assert!(screen_keys_in_nested_value(&json!({"@foo-bar": 1, "@1": 2})).is_ok());
}

/// The empty key and the empty type would come back as the `@vocab` IRI
/// compacted, `ngsi-ld:default-context/` (clause 4.6.4).
#[test]
fn an_empty_key_or_type_is_refused() {
    let error = screen_keys_in_nested_value(&json!({"": "x"})).expect_err("an empty key is refused");
    assert!(matches!(error, CompactKeyError::EmptyKey { .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/");

    for value in [json!({"type": ""}), json!({"@type": ["A", ""]})] {
        let error = screen_keys_in_nested_value(&value).expect_err("an empty type is refused");
        assert!(matches!(error, CompactKeyError::EmptyType { .. }), "{error:?}");
    }
}

/// The keys of a language map are language tags, which the language rules
/// read; neither key rule applies to them.
#[test]
fn the_keys_of_a_language_map_are_left_to_the_language_rules() {
    assert!(screen_keys_in_nested_value(&json!({"languageMap": {"": "x", "@foo": "y"}})).is_ok());
}

/// A value read apart from its document is located from the value itself.
#[test]
fn a_nested_value_is_screened_from_its_own_top() {
    let error = screen_keys_in_nested_value(&json!({"a": {"": 1}})).expect_err("an empty key is refused");
    pretty_assertions::assert_eq!(refused_path(&error), "/a/");
}

/// JSON-LD 1.1 section 9.2 keeps on a node object terms, IRIs and the
/// keywords it lists; the Expansion Algorithm gives the other twelve no
/// expanded value there (step 13.4), so the member vanishes (clause 4.6.4).
#[test]
fn every_keyword_expansion_drops_from_a_node_object_is_refused() {
    for keyword in DROPPED {
        let value = json!({(keyword.into_str()): "x", "name": "y"});
        let error = screen_keys_in_nested_value(&value).expect_err("a dropped keyword is refused");
        let CompactKeyError::DroppedKeyword { path, keyword: refused } = &error else {
            panic!("{keyword}: {error:?}");
        };
        pretty_assertions::assert_eq!(path.to_string(), format!("/{keyword}"));
        pretty_assertions::assert_eq!(*refused, keyword);
    }
}

#[test]
fn a_dropped_keyword_is_refused_at_every_depth() {
    for (value, path) in [
        (json!([{"a": {"@none": 1}}]), "/0/a/@none"),
        (json!({"@nest": {"@vocab": "v"}}), "/@nest/@vocab"),
        (json!({"@list": [{"@language": "en", "b": 1}]}), "/@list/0/@language"),
        (json!({"dataset": {"@none": {"@json": 1}}}), "/dataset/@none/@json"),
    ] {
        let error = screen_keys_in_nested_value(&value).expect_err("a dropped keyword is refused");
        assert!(matches!(error, CompactKeyError::DroppedKeyword { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
}

#[test]
fn the_keywords_a_node_object_keeps_are_admitted() {
    let value = json!({
        "@id": "urn:ngsi-ld:A:1",
        "@type": "T",
        "@index": "i",
        "@nest": {"b": 1},
        "@reverse": {"r": {"@id": "urn:ngsi-ld:B:1"}},
        "@graph": [{"@id": "urn:ngsi-ld:C:1", "d": 1}],
        "@included": [{"@id": "urn:ngsi-ld:E:1", "f": 1}]
    });
    assert!(screen_keys_in_nested_value(&value).is_ok());
}

/// JSON-LD 1.1 section 9.5: a value object keeps `@language`, `@direction`,
/// `@index` and `@type` beside `@value`.
#[test]
fn the_keywords_of_a_value_object_are_admitted() {
    for value in [
        json!({"@value": "x", "@language": "en", "@direction": "ltr", "@index": "i"}),
        json!({"@value": 1, "@type": "T"}),
    ] {
        assert!(screen_keys_in_nested_value(&value).is_ok(), "{value}");
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.4.7.1: the `@value` of a
/// JSON literal is kept as written.
#[test]
fn the_value_of_a_value_object_is_not_read_for_keys() {
    assert!(screen_keys_in_nested_value(&json!({"@value": {"@none": 1, "@foo": 2, "": 3}, "@type": "@json"})).is_ok());
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.4.8 keeps `"@none"` as the
/// language of a value object, where it is no language tag, so it is refused
/// spelled or aliased, whatever the value object holds beside it.
#[test]
fn a_none_language_of_a_value_object_is_refused() {
    let terms = core_and(&[("lingua", TermReading::Keyword(Keyword::Language))]);
    for (value, path) in [
        (json!({"@value": "x", "@language": "@none"}), "/@language"),
        (json!({"@value": "x", "@language": "@none", "@direction": "rtl"}), "/@language"),
        (json!({"a": [{"@value": 1, "lingua": "@none"}]}), "/a/0/lingua"),
        (json!({"@value": {"b": 1}, "@type": "@json", "@language": "@none"}), "/@language"),
    ] {
        let error = screened_under(&value, &terms).expect_err("a none language is refused");
        assert!(matches!(error, CompactKeyError::NoneLanguage { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
}

/// A language tag is kept by expansion, `@none` keys a language map, and the
/// string `"@none"` as a value is data.
#[test]
fn a_language_tag_a_none_language_map_key_and_a_none_string_are_admitted() {
    for value in [
        json!({"@value": "x", "@language": "en", "@direction": "ltr"}),
        json!({"languageMap": {"@none": "x"}}),
        json!({"@value": "@none"}),
        json!({"a": "@none"}),
    ] {
        assert!(screen_keys_in_nested_value(&value).is_ok(), "{value}");
    }
}

/// JSON-LD 1.1 section 9.7: on a set object "the @index key will be ignored
/// when being processed" (Expansion Algorithm step 17.2).
#[test]
fn an_index_beside_set_is_refused() {
    for (value, path) in [
        (json!({"@set": [1, 2], "@index": "i"}), "/@index"),
        (json!({"a": {"@index": "i", "@set": 1}}), "/a/@index"),
    ] {
        let error = screen_keys_in_nested_value(&value).expect_err("an index beside a set is refused");
        assert!(matches!(error, CompactKeyError::DroppedSetIndex { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
}

/// JSON-LD 1.1 section 9.8: a list object keeps its `@index`.
#[test]
fn an_index_beside_list_is_admitted() {
    assert!(screen_keys_in_nested_value(&json!({"@list": [1], "@index": "i"})).is_ok());
}

/// JSON-LD 1.1 section 9.16: `@none` keys a language map or an index map.
#[test]
fn the_none_key_of_a_core_language_or_index_map_is_admitted() {
    for value in [
        json!({"languageMap": {"@none": "x", "en": "y"}}),
        json!({"previousLanguageMap": {"@none": "x"}}),
        json!({"dataset": {"@none": {"a": 1}}}),
        json!({"entityMap": {"@none": ["urn:ngsi-ld:A:1"]}}),
    ] {
        assert!(screen_keys_in_nested_value(&value).is_ok(), "{value}");
    }
}

/// `languageMaps` is an `@list` term, whose items are node objects.
#[test]
fn the_items_of_language_maps_are_node_objects() {
    let error = screen_keys_in_nested_value(&json!({"languageMaps": [{"@none": "x"}]})).expect_err("a dropped keyword is refused");
    assert!(matches!(error, CompactKeyError::DroppedKeyword { keyword: Keyword::None, .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/languageMaps/0/@none");
}

/// JSON-LD 1.1 section 4.1.6: a term aliased to a keyword is that keyword.
#[test]
fn a_key_a_context_aliases_to_a_dropped_keyword_is_refused() {
    let terms = core_and(&[("nada", TermReading::Keyword(Keyword::None))]);
    let error = screened_under(&json!({"nada": 1, "b": 2}), &terms).expect_err("an alias of @none is refused");
    assert!(matches!(error, CompactKeyError::DroppedKeyword { keyword: Keyword::None, .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/nada");
}

#[test]
fn an_alias_of_set_and_index_makes_a_set_object_with_a_dropped_index() {
    let terms = core_and(&[("s", TermReading::Keyword(Keyword::Set)), ("i", TermReading::Keyword(Keyword::Index))]);
    let error = screened_under(&json!({"s": [1], "i": "x"}), &terms).expect_err("an index beside a set is refused");
    assert!(matches!(error, CompactKeyError::DroppedSetIndex { .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/i");
}

#[test]
fn the_none_key_of_a_context_map_term_is_admitted() {
    let terms = core_and(&[("lm", TermReading::LanguageMap), ("ix", TermReading::KeyedMap)]);
    assert!(screened_under(&json!({"lm": {"@none": "x", "en": "y"}, "ix": {"@none": {"a": 1}, "k": {"b": 2}}}), &terms).is_ok());
    let error = screened_under(&json!({"ix": {"k": {"@none": 1}}}), &terms).expect_err("a dropped keyword inside a map value is refused");
    assert!(matches!(error, CompactKeyError::DroppedKeyword { keyword: Keyword::None, .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/ix/k/@none");
}

/// JSON-LD 1.1 API, Expansion Algorithm steps 13.7.4.2 and 13.8.3.7: a
/// language, index, identifier or type map keeps a key only for the items of
/// its value, so an entry holding none is dropped with its key.
#[test]
fn a_map_entry_holding_no_value_is_refused() {
    let terms = core_and(&[("lm", TermReading::LanguageMap), ("ix", TermReading::KeyedMap)]);
    for (value, path) in [
        (json!({"languageMap": {"en": [], "fr": "x"}}), "/languageMap/en"),
        (json!({"previousLanguageMap": {"@none": [], "fr": "x"}}), "/previousLanguageMap/@none"),
        (json!({"dataset": {"k": [], "@none": {"a": 1}}}), "/dataset/k"),
        (json!({"dataset": {"k": [[], {"@set": []}]}}), "/dataset/k"),
        (json!({"entityMap": {"@none": {"@set": [[]]}}}), "/entityMap/@none"),
        (json!({"a": [{"lm": {"en": []}}]}), "/a/0/lm/en"),
        (json!({"ix": {"k": {"@set": []}}}), "/ix/k"),
    ] {
        let error = screened_under(&value, &terms).expect_err("an empty map entry is refused");
        assert!(matches!(error, CompactKeyError::EmptyMapEntry { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
}

/// Expansion keeps an empty array under a term as the member's empty value,
/// and a map entry holding a value, a null among its items left to the null
/// rule.
#[test]
fn an_empty_array_under_a_term_and_a_map_entry_holding_a_value_are_admitted() {
    for value in [
        json!({"a": [], "b": {"@set": []}}),
        json!({"dataset": {"k": [[], 1]}}),
        json!({"dataset": {"k": {"@set": [{"a": 1}]}}}),
        json!({"languageMap": {"en": ["x"]}}),
    ] {
        assert!(screen_keys_in_nested_value(&value).is_ok(), "{value}");
    }
    let error = screen_keys_in_nested_value(&json!({"languageMap": {"en": [null]}})).expect_err("a null is refused");
    assert!(matches!(error, CompactKeyError::NullValue { .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/languageMap/en/0");
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.6: the value of a term typed
/// `@json` is one JSON literal.
#[test]
fn a_value_under_a_context_literal_term_is_not_read_for_keys() {
    let terms = core_and(&[("settings", TermReading::Literal)]);
    assert!(screened_under(&json!({"settings": {"@none": 1, "@foo": 2, "": 3, "n": [null]}}), &terms).is_ok());
}

#[test]
fn a_context_definition_is_not_read_for_keys() {
    assert!(screen_keys_in_nested_value(&json!({"@context": {"@vocab": "https://example.org/"}, "a": 1})).is_ok());
}

/// Expansion Algorithm step 13.4.11.1 drops `@list` at the top level of a
/// document, "to remove the free-floating list"; below it a list is kept.
#[test]
fn a_member_name_a_context_aliases_to_a_dropped_keyword_is_refused() {
    let terms = core_and(&[("nada", TermReading::Keyword(Keyword::None)), ("l", TermReading::Keyword(Keyword::List))]);
    let error = screen_member_name("nada", NameStanding::Attribute, &terms).expect_err("an alias of @none is refused");
    assert!(matches!(error, CompactKeyError::DroppedKeyword { keyword: Keyword::None, .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/nada");
    let error = screen_member_name("l", NameStanding::DocumentTop, &terms).expect_err("an alias of @list at the top is refused");
    assert!(matches!(error, CompactKeyError::DroppedTopLevelList { .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/l");
    assert!(screen_member_name("l", NameStanding::Attribute, &terms).is_ok());
    assert!(screen_member_name("speed", NameStanding::DocumentTop, &terms).is_ok());
}

/// A keyword alias reads by the keyword alone: `@none` is dropped from a node
/// wherever the node stands, and `@list` only at the top level of a document.
#[test]
fn a_keyword_alias_reads_alike_at_every_standing() {
    let terms = core_and(&[("nada", TermReading::Keyword(Keyword::None)), ("l", TermReading::Keyword(Keyword::List))]);
    for standing in [NameStanding::DocumentTop, NameStanding::Attribute, NameStanding::ForeignMember] {
        let reading = member_name_reading("nada", standing, &terms);
        assert!(
            matches!(
                &reading,
                MemberNameReading::Refused(CompactKeyError::DroppedKeyword { keyword: Keyword::None, .. })
            ),
            "{standing:?}: {reading:?}"
        );
    }
    assert!(matches!(
        member_name_reading("l", NameStanding::DocumentTop, &terms),
        MemberNameReading::Refused(CompactKeyError::DroppedTopLevelList { .. })
    ));
    for standing in [NameStanding::Attribute, NameStanding::ForeignMember] {
        pretty_assertions::assert_eq!(member_name_reading("l", standing, &terms), MemberNameReading::Kept, "{standing:?}");
    }
}

/// A name of keyword form and the empty name are refused by what they are
/// written as, wherever they stand.
#[test]
fn a_name_of_keyword_form_and_the_empty_name_are_refused_at_every_standing() {
    for standing in [NameStanding::DocumentTop, NameStanding::Attribute, NameStanding::ForeignMember] {
        let reading = member_name_reading("@foo", standing, ExpansionKeyTerms::core());
        assert!(
            matches!(&reading, MemberNameReading::Refused(CompactKeyError::KeywordFormKey { .. })),
            "{standing:?}: {reading:?}"
        );
        let reading = member_name_reading("", standing, ExpansionKeyTerms::core());
        assert!(
            matches!(&reading, MemberNameReading::Refused(CompactKeyError::EmptyKey { .. })),
            "{standing:?}: {reading:?}"
        );
    }
}

/// JSON-LD 1.1 API, Expansion Algorithm step 13.3: a key whose term maps to
/// null expands to nothing and is dropped with its value, whatever object
/// holds it, before the object is read as a value, list, set or node object.
#[test]
fn a_key_a_context_maps_to_null_is_refused_in_every_object() {
    let terms = core_and(&[("dropped", TermReading::NullMapped)]);
    for (value, path) in [
        (json!({"dropped": 1, "name": "y"}), "/dropped"),
        (json!({"@value": 1, "dropped": 2}), "/dropped"),
        (json!({"@list": [1], "dropped": 2}), "/dropped"),
        (json!({"@set": [1], "dropped": 2}), "/dropped"),
        (json!({"a": [{"dropped": {"b": 1}}]}), "/a/0/dropped"),
        (json!({"dataset": {"k": {"dropped": 1}}}), "/dataset/k/dropped"),
    ] {
        let error = screened_under(&value, &terms).expect_err("a null-mapped key is refused");
        assert!(matches!(error, CompactKeyError::NullMappedTerm { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
    assert!(screen_keys_in_nested_value(&json!({"dropped": 1, "name": "y"})).is_ok());
}

/// ETSI GS CIM 009 clause 5.5.7 and JSON-LD 1.1 API, Expansion Algorithm step
/// 13.3: the name of an attribute or of a sub-attribute whose term maps to
/// null is dropped with its member, which is no value content.
#[test]
fn an_attribute_name_a_context_maps_to_null_reads_as_dropped() {
    let terms = core_and(&[("dropped", TermReading::NullMapped)]);
    for standing in [NameStanding::DocumentTop, NameStanding::Attribute] {
        pretty_assertions::assert_eq!(member_name_reading("dropped", standing, &terms), MemberNameReading::Dropped, "{standing:?}");
        assert!(screen_member_name("dropped", standing, &terms).is_ok(), "{standing:?}");
    }
}

/// ETSI GS CIM 009 clause 4.6.4: a foreign member is part of the Property
/// value the geometry is, so expansion dropping it would change the value.
#[test]
fn a_foreign_member_a_context_maps_to_null_is_refused() {
    let terms = core_and(&[("dropped", TermReading::NullMapped)]);
    let reading = member_name_reading("dropped", NameStanding::ForeignMember, &terms);
    let MemberNameReading::Refused(error) = reading else {
        panic!("a null-mapped foreign member is refused: {reading:?}");
    };
    assert!(matches!(error, CompactKeyError::NullMappedTerm { .. }), "{error:?}");
    pretty_assertions::assert_eq!(refused_path(&error), "/dropped");
    assert!(screen_member_name("dropped", NameStanding::ForeignMember, &terms).is_err());
}

#[test]
fn relocating_a_dropped_keyword_keeps_its_keyword() {
    let error = screen_keys_in_nested_value(&json!({"@vocab": "v"})).expect_err("a dropped keyword is refused");
    let at = JsonPointer::from_walk(&[PathSegment::Member("p"), PathSegment::Member("value")]);
    let relocated = error.relocated(|path| JsonPointer::from_segments(at.segments().iter().chain(path.segments()).cloned().collect()));
    pretty_assertions::assert_eq!(
        relocated,
        CompactKeyError::DroppedKeyword {
            path: JsonPointer::from_walk(&[PathSegment::Member("p"), PathSegment::Member("value"), PathSegment::Member("@vocab")]),
            keyword: Keyword::Vocab,
        }
    );
}

/// Clauses 4.5.0 and 5.2.1: JSON-LD expansion removes a `null` with the
/// entry or the array item holding it, wherever it stands.
#[test]
fn a_json_null_inside_a_value_is_refused_where_it_stands() {
    let terms = core_and(&[("lm", TermReading::LanguageMap)]);
    for (value, path) in [
        (json!(null), "/"),
        (json!({"a": null, "b": 1}), "/a"),
        (json!([1, null]), "/1"),
        (json!({"a": [{"b": null}]}), "/a/0/b"),
        (json!({"@value": null}), "/@value"),
        (json!({"@list": [null]}), "/@list/0"),
        (json!({"lm": {"en": null}}), "/lm/en"),
    ] {
        let error = screened_under(&value, &terms).expect_err("a null is refused");
        assert!(matches!(error, CompactKeyError::NullValue { .. }), "{value}: {error:?}");
        pretty_assertions::assert_eq!(refused_path(&error), path, "{value}");
    }
}

/// Clause 5.2.1: "there is still the possibility of using a JSON null literal
/// {"@type": "@json", "@value": null}", which expansion does not remove.
#[test]
fn a_json_null_inside_a_json_literal_is_admitted() {
    let terms = core_and(&[("j", TermReading::Keyword(Keyword::Json))]);
    for value in [
        json!({"@type": "@json", "@value": null}),
        json!({"a": {"@value": {"b": null}, "@type": "@json"}}),
        json!({"a": {"@value": [null], "@type": "j"}}),
        json!({"json": {"b": null}}),
    ] {
        assert!(screened_under(&value, &terms).is_ok(), "{value}");
    }
}
