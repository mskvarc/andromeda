use crate::{
    attribute::object_list::ObjectListEntryRefusal,
    attribute_strip::AttributeStrip,
    bounded_read_failure::BoundedReadFailure,
    node_refusal::{NodeReadError, NodeRefusal, RefusedNode},
    request_body::{DecodeBounds, RequestBody, read_within_bounds},
    request_node::NodeRead,
    temporal::{
        plural_member_refusal::PluralMemberRefusal,
        written_temporal_entity::{WrittenScope, WrittenTemporalEntity},
    },
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_entity::{document::slot::Slot, scopes::Scopes};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::scope::path::ScopePath;
use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, value_census::JsonValueLimit};
use andromeda_ngsi_ld_representation::{
    compact_node::{bounded_piece::BoundedPiece, context_reading::ContextReading},
    container_terms::ContainerTerms,
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
    payload_budget::PayloadBudgetExceeded,
    redefining_term::DefinedTerm,
    value_budget::ValueBudget,
};
use sonic_rs::{Value, json};
use std::num::NonZeroUsize;

/// The body decoded as a client's Temporal Evolution.
fn written(body: &Value) -> Result<WrittenTemporalEntity, sonic_rs::Error> {
    WrittenTemporalEntity::from_request_text(body.to_string().as_bytes(), ContextReading::keyword_spellings())
}

/// `attribute` as the entity `attribute` of a body, unfolded and written back.
fn unfolded(attribute: &Value) -> Value {
    let body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "attribute": attribute});
    let entity = written(&body).expect("the body decodes");
    sonic_rs::to_string(&entity)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the body writes")["attribute"]
        .clone()
}

/// The refusal `attribute` is refused with.
fn refusal(attribute: &Value) -> PluralMemberRefusal {
    let body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "attribute": attribute});
    let raw = RawJson::validated(body.to_string()).expect("raw JSON");
    let error = WrittenTemporalEntity::from_node(raw.piece()).expect_err("the attribute is refused");
    match error {
        NodeReadError::Refused(RefusedNode {
            refusal: NodeRefusal::PluralMember(refusal),
            ..
        }) => *refusal,
        other @ NodeReadError::Refused(_) => panic!("not a plural member refusal: {other:?}"),
    }
}

/// Clause 4.5.9, EXAMPLE 1: each pair is the value and the instant it was
/// observed at.
#[test]
fn each_pair_becomes_the_instance_it_stands_for() {
    let attribute = json!({"type": "Property", "values": [["Joe Bloggs", "2022-08-09T18:25:02Z"], ["Bill Smith", "2022-08-10T18:25:02Z"]]});
    pretty_assertions::assert_eq!(
        unfolded(&attribute),
        json!([
            {"type": "Property", "value": "Joe Bloggs", "observedAt": "2022-08-09T18:25:02Z"},
            {"type": "Property", "value": "Bill Smith", "observedAt": "2022-08-10T18:25:02Z"}
        ])
    );
}

/// Clause 4.5.9 holds every family's pairs in its own member, the value of a
/// `LanguageProperty`, `JsonProperty` and `VocabProperty` wrapped in a
/// one-member object (EXAMPLES 2 to 7); each unfolds to the family's value
/// member holding the value alone.
#[test]
fn every_family_unfolds_into_its_own_value_member() {
    let instant = "2022-08-09T18:25:02Z";
    for (attribute, instance) in [
        (
            json!({"type": "Relationship", "objects": [[["urn:ngsi-ld:Device:1", "urn:ngsi-ld:Device:2"], instant]]}),
            json!({"type": "Relationship", "object": ["urn:ngsi-ld:Device:1", "urn:ngsi-ld:Device:2"], "observedAt": instant}),
        ),
        (
            json!({"type": "LanguageProperty", "languageMaps": [[{"languageMap": {"en": "yes", "fr": "oui"}}, instant]]}),
            json!({"type": "LanguageProperty", "languageMap": {"en": "yes", "fr": "oui"}, "observedAt": instant}),
        ),
        (
            json!({"type": "JsonProperty", "jsons": [[{"json": [{"id": "85a6cc52"}]}, instant]]}),
            json!({"type": "JsonProperty", "json": [{"id": "85a6cc52"}], "observedAt": instant}),
        ),
        (
            json!({"type": "VocabProperty", "vocabs": [[{"vocab": "Male"}, instant]]}),
            json!({"type": "VocabProperty", "vocab": "Male", "observedAt": instant}),
        ),
        (
            json!({"type": "ListProperty", "valueLists": [[["First", "Second"], instant]]}),
            json!({"type": "ListProperty", "valueList": ["First", "Second"], "observedAt": instant}),
        ),
        (
            json!({"type": "ListRelationship", "objectLists": [[["urn:ngsi-ld:Person:Alice"], instant]]}),
            // The model writes the normalized object list of Table 5.2.37-1.
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Person:Alice"}], "observedAt": instant}),
        ),
    ] {
        pretty_assertions::assert_eq!(unfolded(&attribute), json!([instance]));
    }
}

/// A geometry pair unfolds into the `GeoProperty` instance it stands for.
#[test]
fn a_geometry_pair_unfolds_into_a_geo_property_instance() {
    let attribute = json!({"type": "GeoProperty", "values": [[{"type": "Point", "coordinates": [1, 2]}, "2022-08-09T18:25:02Z"]]});
    let unfolded = unfolded(&attribute);
    pretty_assertions::assert_eq!(unfolded[0]["type"], json!("GeoProperty"));
    pretty_assertions::assert_eq!(unfolded[0]["value"]["type"], json!("Point"));
    pretty_assertions::assert_eq!(unfolded[0]["observedAt"], json!("2022-08-09T18:25:02Z"));
}

/// Clause 4.4: a temporal instance reads a geometry whose type is written
/// `@type`, as every other write does.
#[test]
fn a_temporal_instance_reads_a_geometry_written_with_the_keyword_spelling_of_type() {
    let attribute = json!({"type": "GeoProperty", "value": {"@type": "Point", "coordinates": [1.5, 2.5]}, "observedAt": "2024-01-01T00:00:00Z"});
    let unfolded = unfolded(&attribute);
    pretty_assertions::assert_eq!(unfolded[0]["value"], json!({"type": "Point", "coordinates": [1.5, 2.5]}));
}

/// Clause 4.5.22.2 and Table 5.2.37-1: a temporal instance holds the entries
/// a `ListRelationship` holds, so a node reference is refused there too.
#[test]
fn a_temporal_instance_refuses_an_entry_written_as_a_node_reference() {
    let body = json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "route": [{"type": "ListRelationship", "objectList": [{"id": "urn:ngsi-ld:City:1"}], "observedAt": "2024-01-01T00:00:00Z"}]
    });
    let raw = RawJson::validated(body.to_string()).expect("raw JSON");
    let Err(NodeReadError::Refused(RefusedNode { path, refusal })) = WrittenTemporalEntity::from_node(raw.piece()) else {
        panic!("the instance is refused: {body}");
    };
    pretty_assertions::assert_eq!(path.to_string(), "/route/0/objectList");
    let NodeRefusal::Member { source, .. } = &refusal else {
        panic!("a member refusal: {refusal}");
    };
    pretty_assertions::assert_eq!(
        JsonErrorText::without_position(source).to_string(),
        ObjectListEntryRefusal::NodeReference.to_string()
    );
}

/// Clause 4.5.9 has the object "only contain" its plural member: an instance
/// member beside the pairs, which no element could carry, is refused rather
/// than copied into every instance.
#[test]
fn a_member_beside_the_pairs_is_refused() {
    for attribute in [
        json!({"type": "Property", "unitCode": "KMH", "values": [[60, "2020-08-01T12:00:00Z"]]}),
        json!({"type": "Property", "datasetId": "urn:ngsi-ld:Dataset:a", "values": [[60, "2020-08-01T12:00:00Z"]]}),
        json!({"type": "Property", "accuracy": {"type": "Property", "value": 1}, "values": [[60, "2020-08-01T12:00:00Z"]]}),
    ] {
        assert!(matches!(refusal(&attribute), PluralMemberRefusal::MemberBesidePairs { .. }), "{attribute}");
    }
}

/// Every element of the plural member is a pair: an instance object, a bare
/// value and a pair missing or adding an element are refused.
#[test]
fn an_element_that_is_no_pair_is_refused() {
    for element in [
        json!({"value": 60, "observedAt": "2020-08-01T12:00:00Z"}),
        json!(60),
        json!([60]),
        json!([60, "2020-08-01T12:00:00Z", "2020-08-01T13:00:00Z"]),
    ] {
        let attribute = json!({"type": "Property", "values": [element]});
        assert!(matches!(refusal(&attribute), PluralMemberRefusal::NotAPair { .. }), "{element}");
    }
    let attribute = json!({"type": "Property", "values": {"value": 60}});
    assert!(matches!(refusal(&attribute), PluralMemberRefusal::NotAnArray { .. }));
}

/// A wrapped family's value is refused unwrapped, wrapped under another
/// member, or wrapped beside a second member.
#[test]
fn a_wrapped_value_outside_its_one_member_object_is_refused() {
    for element in [
        json!({"en": "yes"}),
        json!({"value": {"en": "yes"}}),
        json!({"languageMap": {"en": "yes"}, "observedAt": "2020-08-01T12:00:00Z"}),
    ] {
        let attribute = json!({"type": "LanguageProperty", "languageMaps": [[element, "2020-08-01T12:00:00Z"]]});
        assert!(matches!(refusal(&attribute), PluralMemberRefusal::UnwrappedValue { .. }), "{element}");
    }
}

/// On the `observedAt` axis the instant is the instance's `observedAt`, which
/// is a date-time string.
#[test]
fn an_instant_that_is_no_string_is_refused() {
    let attribute = json!({"type": "Property", "values": [[60, null]]});
    assert!(matches!(refusal(&attribute), PluralMemberRefusal::InstantNotAString { .. }));
}

/// Clause 4.6.3 admits at most six fractional-second digits in the entity
/// `expiresAt` a write carries.
#[test]
fn an_entity_expires_at_beyond_six_fractional_digits_is_refused() {
    let body = |expires_at: &str| json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "expiresAt": expires_at});
    assert!(written(&body("2099-03-04T05:06:07.123456789Z")).is_err());
    assert!(written(&body("2099-03-04T05:06:07.1234567Z")).is_err());
    let kept = written(&body("2099-03-04T05:06:07.123456Z")).expect("six digits");
    pretty_assertions::assert_eq!(kept.expires_at.map(|instant| instant.timestamp_subsec_micros()), Some(123_456));
}

/// An object naming no family, or not holding its family's member, is an
/// instance and is read as one.
#[test]
fn an_object_without_its_family_plural_member_is_an_instance() {
    let attribute = json!({"type": "Property", "value": 60, "observedAt": "2020-08-01T12:00:00Z"});
    pretty_assertions::assert_eq!(unfolded(&attribute), json!([attribute]));
}

/// Clause 4.5.6: a reified Scope dates the paths it names and is read apart; a
/// Scope written as paths is carried by the entity.
#[test]
fn only_a_reified_scope_is_a_history() {
    let reified =
        written(&json!({"id": "urn:ngsi-ld:V:1", "scope": {"type": "Property", "value": "/Madrid", "observedAt": "2020-01-01T00:00:00Z"}})).expect("a body");
    assert!(matches!(reified.scope, Some(WrittenScope::Reified(ref instances)) if instances.len() == 1));
    let several = written(&json!({"id": "urn:ngsi-ld:V:1", "scope": [
        {"type": "Property", "value": "/Madrid", "observedAt": "2020-01-01T00:00:00Z"},
        {"type": "Property", "value": "/Company", "observedAt": "2020-01-02T00:00:00Z"}
    ]}))
    .expect("a body");
    assert!(matches!(several.scope, Some(WrittenScope::Reified(ref instances)) if instances.len() == 2));
    let paths = written(&json!({"id": "urn:ngsi-ld:V:1", "scope": ["/Madrid", "/Company"]})).expect("a body");
    assert!(matches!(paths.scope, Some(WrittenScope::Paths(_))));
}

/// The Scope paths `paths` name.
fn scopes(paths: &[&str]) -> Scopes {
    Scopes::try_from_paths(paths.iter().map(|path| path.parse::<ScopePath>().expect("a valid scope path"))).expect("at least one path")
}

/// Clause 4.18 with JSON-LD 1.1 API section 6.3.2: under a default language
/// compaction writes each Scope as a value object, which holds the Scope
/// string and is no instance of a reified Scope, so the entity carries it.
#[test]
fn a_scope_written_as_value_objects_is_the_paths_it_holds() {
    for (scope, paths) in [
        (json!({"@value": "/Madrid"}), vec!["/Madrid"]),
        (
            json!([{"@value": "/Madrid"}, {"@value": "/Fleet", "@language": "fr"}]),
            vec!["/Madrid", "/Fleet"],
        ),
        (json!([{"@value": "/Madrid"}, "/Fleet"]), vec!["/Madrid", "/Fleet"]),
    ] {
        let body = written(&json!({"id": "urn:ngsi-ld:V:1", "scope": scope})).expect("a body");
        let Some(WrittenScope::Paths(member)) = &body.scope else {
            panic!("the paths of {scope}: {:?}", body.scope);
        };
        pretty_assertions::assert_eq!(member.slot(), &Slot::Set(scopes(&paths)), "{scope}");
        let (fragment, reified) = body.into_fragment();
        assert!(fragment.scope.is_some() && reified.is_none(), "{scope}");
    }
}

/// A value object holding no Scope string, or an array mixing value objects
/// with instances, is neither a Scope nor a history of instances.
#[test]
fn a_scope_mixing_value_objects_and_instances_is_refused() {
    for scope in [
        json!({"@value": 5}),
        json!([{"@value": "/Madrid"}, {"type": "Property", "value": "/Fleet", "observedAt": "2020-01-01T00:00:00Z"}]),
    ] {
        assert!(written(&json!({"id": "urn:ngsi-ld:V:1", "scope": scope})).is_err(), "{scope}");
    }
}

/// Clause 5.2.2: the entity's own system times, which a producer may not
/// supply, are not read; a fragment names no `id` or `type` where the path
/// names the evolution.
#[test]
fn a_fragment_may_omit_the_identity_and_drops_system_times() {
    let entity = written(&json!({"createdAt": "2020-01-01T00:00:00Z", "speed": [{"type": "Property", "value": 1}]})).expect("a body");
    assert!(entity.id.is_none() && entity.type_.is_none());
    pretty_assertions::assert_eq!(entity.attrs.len(), 1);
    assert!(entity.has_attributes());
}

/// Clause 5.6.11.4: the attributes a proxied registration covers leave the
/// body; the rest is what remains.
#[test]
fn stripping_attributes_reports_what_remains() {
    let mut entity = written(&json!({"speed": [{"type": "Property", "value": 1}], "fuel": [{"type": "Property", "value": 2}]})).expect("a body");
    let speed = "speed".parse().expect("an attribute name");
    pretty_assertions::assert_eq!(entity.strip_attributes(&[speed], &[]), AttributeStrip::Narrowed);
    pretty_assertions::assert_eq!(entity.attrs.len(), 1);
}

/// Clause 5.2.1: no member of a Temporal Evolution admits a JSON `null`, an
/// optional one included.
#[test]
fn a_json_null_on_an_optional_member_is_refused() {
    for member in ["id", "type", "expiresAt", "scope"] {
        let mut body =
            json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}]});
        body[member] = Value::new();
        assert!(written(&body).is_err(), "{member}");
    }
    let observed_null = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": [{"type": "Property", "value": 1, "observedAt": null}]});
    assert!(written(&observed_null).is_err());
}

/// The bounds of an entity value limit of `entity_values`.
fn bounds(entity_values: usize) -> DecodeBounds {
    DecodeBounds::new(
        GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
        JsonValueLimit::new(NonZeroUsize::new(entity_values).expect("a positive limit")),
    )
}

/// The body decoded as a client's Temporal Evolution within an entity value
/// limit of `entity_values`.
fn written_within(body: &Value, entity_values: usize) -> WrittenTemporalEntity {
    read_within_bounds::<WrittenTemporalEntity>(body.to_string().as_bytes(), ContextReading::keyword_spellings(), bounds(entity_values))
        .expect("the body decodes")
}

/// What the reading of the body keeps against an entity value limit of
/// `entity_values`, up to where it stops.
fn kept_within(body: &Value, entity_values: usize) -> WrittenTemporalEntity {
    let raw = RawJson::validated(body.to_string()).expect("JSON");
    let budget = ValueBudget::new(bounds(entity_values).entity_values());
    let node = BoundedPiece::new(raw.piece(), bounds(entity_values).geometry_positions(), &budget);
    WrittenTemporalEntity::read_node(ContextReading::keyword_spellings().read(node)).expect("the body decodes")
}

/// Whether the body, decoded as a client's Temporal Evolution within an
/// entity value limit of `entity_values`, is refused over that limit.
fn refused_within(body: &Value, entity_values: usize) -> bool {
    matches!(
        read_within_bounds::<WrittenTemporalEntity>(body.to_string().as_bytes(), ContextReading::keyword_spellings(), bounds(entity_values)),
        Err(BoundedReadFailure::OverBudget(PayloadBudgetExceeded::EntityJsonValues { .. }))
    )
}

fn instances(count: usize) -> Value {
    Value::from(vec![json!({"type": "Property", "value": 1, "observedAt": "2030-01-01T00:00:00Z"}); count])
}

/// Clause 6.3.2: an evolution past the entity value limit is cut one value
/// past it and refused there, as the count of the evolution refuses it.
#[test]
fn the_instances_of_an_evolution_past_the_limit_are_cut() {
    let body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": instances(80)});
    assert!(kept_within(&body, 10).attrs["speed"].len() < 80);
    assert!(refused_within(&body, 10));
    pretty_assertions::assert_eq!(written_within(&body, 1_000).attrs["speed"].len(), 80);
    pretty_assertions::assert_eq!(written(&body).expect("the body decodes").attrs["speed"].len(), 80);
}

#[test]
fn the_pairs_of_a_simplified_attribute_past_the_limit_are_cut() {
    let pairs = Value::from(vec![json!([1, "2030-01-01T00:00:00Z"]); 80]);
    let body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": {"type": "Property", "values": pairs}});
    assert!(kept_within(&body, 10).attrs["speed"].len() < 80);
    assert!(refused_within(&body, 10));
    pretty_assertions::assert_eq!(written_within(&body, 1_000).attrs["speed"].len(), 80);
}

fn observed_instances(count: usize) -> Value {
    json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": instances(count)})
}

fn plain_instances(count: usize) -> Value {
    json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": Value::from(vec![json!({"type": "Property", "value": 1}); count])})
}

fn simplified_pairs(count: usize) -> Value {
    let pairs = Value::from(vec![json!([1, "2030-01-01T00:00:00Z"]); count]);
    json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": {"type": "Property", "values": pairs}})
}

/// Clause 6.3.2: under a limit of 1,000 values an evolution counts three
/// values of its own (itself, its `id` and its `type`) and one for its
/// attribute, so it holds at most 249 instances with `observedAt` or
/// simplified pairs (each the instance, its family, its `observedAt` and its
/// value) and 332 instances without `observedAt` (each the instance, its
/// family and its value). The reading charges each what the count is certain
/// to make of it, so it stops at the instance past each, reads a body of as
/// many as an evolution within the limit holds whole, and refuses a body of
/// one more.
#[test]
fn the_reading_stops_one_instance_past_what_an_evolution_within_the_limit_holds() {
    for (shape, body, within) in [
        ("instances with observedAt", observed_instances as fn(usize) -> Value, 249),
        ("instances without observedAt", plain_instances, 332),
        ("simplified pairs", simplified_pairs, 249),
    ] {
        pretty_assertions::assert_eq!(kept_within(&body(3_000), 1_000).attrs["speed"].len(), within + 1, "{shape}");
        pretty_assertions::assert_eq!(written_within(&body(within), 1_000).attrs["speed"].len(), within, "{shape}");
        assert!(refused_within(&body(within + 1), 1_000), "{shape}");
    }
}

/// The object holding simplified pairs is no instance, so an attribute of no
/// pairs costs the count its member alone, and the reading charges it no
/// more.
#[test]
fn an_attribute_of_no_pairs_is_charged_its_member_alone() {
    let mut body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
    for index in 0..997 {
        body[format!("a{index}").as_str()] = json!({"type": "Property", "values": []});
    }
    pretty_assertions::assert_eq!(written_within(&body, 1_000).attrs.len(), 997);
}

/// Clause 6.3.2: the write counts a reified Scope as a document of its own,
/// beside the evolution's, each held to the limit apart. Under a limit of
/// 1,000 values a Scope of 240 instances counts 962 (itself, its member and
/// four values an instance) and the attribute of 240 instances 964, so the
/// two are read whole together; a Scope of 300 instances counts 1,202 and
/// is refused.
#[test]
fn a_reified_scope_is_held_to_the_limit_apart_from_the_attributes() {
    let body = |scopes: usize| {
        let scope = Value::from(vec![json!({"type": "Property", "value": "/a", "observedAt": "2030-01-01T00:00:00Z"}); scopes]);
        json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "scope": scope, "speed": instances(240)})
    };
    let both = written_within(&body(240), 1_000);
    assert!(
        matches!(both.scope, Some(WrittenScope::Reified(ref instances)) if instances.len() == 240),
        "{:?}",
        both.scope
    );
    pretty_assertions::assert_eq!(both.attrs["speed"].len(), 240);
    assert!(refused_within(&body(300), 1_000));
}

/// An `id`, `type` or `expiresAt` written again replaces the earlier one, so
/// the evolution counts it once.
#[test]
fn a_member_of_the_evolution_written_again_is_charged_once() {
    let body = |copies: usize| {
        let own = r#""id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","expiresAt":"2030-01-01T00:00:00Z""#;
        format!(r#"{{{},"speed":{}}}"#, vec![own; copies].join(","), instances(248))
    };
    for copies in [1, 4] {
        let read = read_within_bounds::<WrittenTemporalEntity>(body(copies).as_bytes(), ContextReading::keyword_spellings(), bounds(1_000));
        assert!(read.is_ok(), "{copies}: {read:?}");
    }
}

#[test]
fn the_attributes_of_an_evolution_past_the_limit_are_cut() {
    let mut body = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"});
    for index in 0..80 {
        body[format!("a{index}").as_str()] = instances(1);
    }
    assert!(kept_within(&body, 10).attrs.len() < 80);
    assert!(refused_within(&body, 10));
    pretty_assertions::assert_eq!(written_within(&body, 1_000).attrs.len(), 80);
}

/// A context redefining `location` under `loc` and `scope` under `sc`.
fn redefining_terms() -> ContextTerms {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.redefine("loc", "location");
    aliases.redefine("sc", "scope");
    ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
}

/// Clause 5.6.11.4: an attribute written under a term that redefines a core
/// attribute name is held as written and is "remaining input data" all the
/// same, and the attributes a proxied registration covers leave the body by
/// the key they are written under, a held one too. A held `scope` is no
/// attribute.
#[test]
fn an_attribute_held_as_written_remains_and_is_stripped_by_its_key() {
    let terms = redefining_terms();
    let body = json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "sc": "/a",
        "loc": [{"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}]
    });
    let mut entity = WrittenTemporalEntity::from_request_text(body.to_string().as_bytes(), terms.reading()).expect("the body decodes");
    assert!(entity.attrs.is_empty() && entity.has_attributes(), "{entity:?}");
    pretty_assertions::assert_eq!(entity.strip_attributes(&[], &[DefinedTerm::new("loc")]), AttributeStrip::Emptied);
    assert!(!entity.has_attributes(), "{entity:?}");
    pretty_assertions::assert_eq!(entity.redefined.iter().map(|member| member.key().as_str()).collect::<Vec<_>>(), ["sc"]);
}
