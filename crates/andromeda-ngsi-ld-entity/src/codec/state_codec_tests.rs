//! Round trips and refusals of the stored-document codec.

use crate::{
    codec::stored_document_fixtures::{
        COORDINATES,
        GEO_PROPERTY,
        GEOJSON,
        LIST_RELATIONSHIP,
        PROPERTY,
        RELATIONSHIP,
        VOCAB_PROPERTY,
        date_time,
        entity,
        every_family_document,
        ngsi,
        property,
        stamped,
        stored_order_document,
    },
    entity_state::EntityState,
    expanded_value_name::ExpandedValueName,
    family_value::FamilyValue,
    geo_value::GeoValue,
    list_object::ListObject,
    member_shape::MemberShape,
    node_id::NodeId,
    refusal::EntityRefusal,
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::{bounding_box::BoundingBoxError, form::GeometryForm, geojson::GeometryError};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Object, Value, ValueRef, json};
use std::str::FromStr;

/// `value` with every number replaced by its canonical exact spelling, so two
/// documents compare by numeric value as the round-trip contract states.
fn by_value(value: Value) -> Value {
    match value.as_ref() {
        ValueRef::Number(_) => JsonNumber::from_str(&value.to_string()).map_or(value, |exact| {
            sonic_rs::from_str(&exact.to_string()).expect("an exact number spells a JSON number")
        }),
        ValueRef::Array(items) => items.iter().cloned().map(by_value).collect(),
        ValueRef::Object(members) => {
            let mut exact = Object::new();
            for (key, member) in members {
                exact.insert(key, by_value(member.clone()));
            }
            Value::from(exact)
        }
        ValueRef::Null | ValueRef::Bool(_) | ValueRef::String(_) => value,
    }
}

/// Decode `document`, encode the state, and parse the result back.
fn round_trip(document: &Value) -> Value {
    let bytes = sonic_rs::to_vec(document).expect("a JSON document");
    let state = EntityState::from_slice(&bytes).expect("a stored entity");
    let encoded = state.to_vec().expect("the state encodes");
    sonic_rs::from_slice(&encoded).expect("the encoding is JSON")
}

/// Decode `document` and return the refusal.
fn refusal(document: &Value) -> EntityRefusal {
    let bytes = sonic_rs::to_vec(document).expect("a JSON document");
    EntityState::from_slice(&bytes).expect_err("the document is refused")
}

#[test]
fn every_family_round_trips_with_every_optional_member() {
    let document = every_family_document();
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// `value` without a `createdAt` or `modifiedAt` member in any object.
fn without_system_times(value: Value) -> Value {
    match value.as_ref() {
        ValueRef::Array(items) => items.iter().cloned().map(without_system_times).collect(),
        ValueRef::Object(members) => {
            let mut kept = Object::new();
            for (key, member) in members {
                if key != ngsi("createdAt") && key != ngsi("modifiedAt") {
                    kept.insert(key, without_system_times(member.clone()));
                }
            }
            Value::from(kept)
        }
        ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) => value,
    }
}

/// Table 5.2.14-1: a document written without `sysAttrs` carries no
/// `createdAt` or `modifiedAt` at any depth, and is byte for byte the document
/// of the same state holding none; written with them, it is the stored
/// document.
#[test]
fn a_document_written_without_system_times_is_the_document_of_the_state_holding_none() {
    let nested = entity(&json!({"https://ex.org/speed": [stamped(json!({
        "@type": [PROPERTY],
        ngsi("hasValue"): [{"@value": 1}],
        "https://ex.org/accuracy": [stamped(json!({"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 0.5}]}))]
    }))]}));
    for document in [every_family_document(), nested] {
        let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("a JSON document")).expect("a stored entity");
        let unstamped = EntityState::from_slice(&sonic_rs::to_vec(&without_system_times(document)).expect("a JSON document")).expect("a stored entity");
        pretty_assertions::assert_eq!(state.to_vec_with(SysAttrsInclusion::Strip).ok(), unstamped.to_vec().ok());
        pretty_assertions::assert_eq!(state.to_vec_with(SysAttrsInclusion::Include).ok(), state.to_vec().ok());
    }
}

#[test]
fn instances_keep_their_stored_order_with_the_default_in_the_middle() {
    let document = stored_order_document();
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn list_relationship_items_keep_their_bare_or_wrapped_spelling() {
    let document = entity(&json!({
        "https://ex.org/route": [stamped(json!({
            "@type": [LIST_RELATIONSHIP],
            ngsi("hasObjectList"): [{"@list": [
                {ngsi("hasObject"): [{"@id": "urn:ngsi-ld:Stop:2"}]},
                {"@id": "urn:ngsi-ld:Stop:1"}
            ]}]
        }))]
    }));
    let bytes = sonic_rs::to_vec(&document).expect("JSON");
    let state = EntityState::from_slice(&bytes).expect("a stored entity");
    let objects = state
        .attributes()
        .get("https://ex.org/route")
        .and_then(|instances| instances.get(None))
        .map(|instance| instance.value().clone());
    let Some(FamilyValue::ListRelationship { objects, .. }) = objects else {
        panic!("a ListRelationship");
    };
    assert!(matches!(objects.as_slice(), [ListObject::Wrapped(_), ListObject::Bare(_)]));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn list_relationship_items_written_as_plain_strings_round_trip_exactly() {
    let document = entity(&json!({
        "https://ex.org/route": [stamped(json!({
            "@type": [LIST_RELATIONSHIP],
            ngsi("hasObjectList"): [{"@list": [
                {"@value": "urn:ngsi-ld:Stop:1"},
                {"@id": "urn:ngsi-ld:Stop:2"}
            ]}]
        }))]
    }));
    let bytes = sonic_rs::to_vec(&document).expect("JSON");
    let state = EntityState::from_slice(&bytes).expect("a stored entity");
    let objects = state
        .attributes()
        .get("https://ex.org/route")
        .and_then(|instances| instances.get(None))
        .map(|instance| instance.value().clone());
    let Some(FamilyValue::ListRelationship { objects, .. }) = objects else {
        panic!("a ListRelationship");
    };
    assert!(matches!(objects.as_slice(), [ListObject::Literal(_), ListObject::Bare(_)]));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn numbers_are_written_in_their_canonical_exact_spelling() {
    let written = r#"[{"@value": 1.50}, {"@value": -0}, {"@value": 1e2}, {"@value": 123456789012345678901234567890}, {"@value": 0.1}, {"@value": 1e-400}, {"@value": 12345678901234567890.123456789}]"#;
    let document = entity(&json!({"https://ex.org/n": [property(&json!("numbers"))]}))
        .to_string()
        .replace(r#""numbers""#, written);
    let state = EntityState::from_slice(document.as_bytes()).expect("a stored entity");
    let encoded = String::from_utf8(state.to_vec().expect("the state encodes")).expect("UTF-8");
    let values: Vec<&str> = JsonPiece::new(&encoded)
        .elements()
        .and_then(|nodes| {
            nodes
                .first()?
                .member("https://ex.org/n")?
                .elements()?
                .first()?
                .member(ngsi("hasValue"))?
                .elements()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|node| node.member("@value").map(JsonPiece::text))
        .collect();
    pretty_assertions::assert_eq!(
        values,
        vec![
            "1.5",
            "0",
            "100",
            "123456789012345678901234567890",
            "0.1",
            "1e-400",
            "12345678901234567890.123456789"
        ]
    );
}

#[test]
fn every_geometry_type_round_trips_including_altitude() {
    let point = |coordinates: Value| json!({"@list": coordinates});
    let position = |ordinates: &[f64]| point(ordinates.iter().map(|ordinate| json!({"@value": ordinate})).collect());
    let ring = json!({"@list": [position(&[0.0, 0.0, 5.0]), position(&[1.0, 0.0, 5.0]), position(&[1.0, 1.0, 5.0]), position(&[0.0, 0.0, 5.0])]});
    let geometries = [
        ("Point", position(&[1.5, 2.25])),
        ("MultiPoint", json!({"@list": [position(&[1.0, 2.0, 5.0]), position(&[3.0, 4.0, 5.0])]})),
        ("LineString", json!({"@list": [position(&[0.0, 0.0, 10.0]), position(&[1.0, 1.0, 50.0])]})),
        ("MultiLineString", json!({"@list": [{"@list": [position(&[0.0, 0.0]), position(&[1.0, 1.0])]}]})),
        ("Polygon", json!({"@list": [&ring]})),
        ("MultiPolygon", json!({"@list": [{"@list": [&ring]}, {"@list": []}]})),
    ];
    for (geometry_type, coordinates) in geometries {
        let document = entity(&json!({
            ngsi("location"): [stamped(json!({
                "@type": [GEO_PROPERTY],
                ngsi("hasValue"): [{"@type": [format!("{GEOJSON}{geometry_type}")], (COORDINATES): [coordinates]}]
            }))]
        }));
        pretty_assertions::assert_eq!(by_value(round_trip(&document)), by_value(document), "{geometry_type}");
    }
}

#[test]
fn a_string_encoded_geometry_is_kept_as_its_string() {
    let text = "{\"type\":\"Point\",\"coordinates\":[1,2]}";
    let document = entity(&json!({
        ngsi("location"): [stamped(json!({"@type": [GEO_PROPERTY], ngsi("hasValue"): [{"@value": text}]}))]
    }));
    let bytes = sonic_rs::to_vec(&document).expect("JSON");
    let state = EntityState::from_slice(&bytes).expect("a stored entity");
    let geometry = state
        .attributes()
        .get(ngsi("location"))
        .and_then(|instances| instances.get(None))
        .and_then(|instance| instance.value().geometry().cloned());
    assert!(matches!(&geometry, Some(GeoValue::Encoded(encoded)) if encoded.as_str() == text && matches!(encoded.form(), GeometryForm::Point(_))));
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn a_geometry_coming_before_its_type_is_still_read_as_a_geometry() {
    let bytes = format!(
        r#"[{{"@id":"urn:ngsi-ld:B:1","@type":["https://ex.org/B"],"{loc}":[{{"{value}":[{{"{coordinates}":[{{"@list":[{{"@value":1}},{{"@value":2}}]}}],"@type":["{GEOJSON}Point"]}}],"@type":["{GEO_PROPERTY}"]}}]}}]"#,
        loc = ngsi("location"),
        value = ngsi("hasValue"),
        coordinates = COORDINATES,
    );
    let state = EntityState::from_slice(bytes.as_bytes()).expect("a stored entity");
    let geometry = state
        .attributes()
        .get(ngsi("location"))
        .and_then(|instances| instances.get(None))
        .and_then(|instance| instance.value().geometry().map(GeoValue::form).cloned());
    assert!(matches!(geometry, Some(GeometryForm::Point(_))));
}

#[test]
fn two_instances_with_one_dataset_id_are_refused_naming_the_attribute_and_the_dataset() {
    let instance = json!({"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 1}], ngsi("datasetId"): [{"@id": "urn:ngsi-ld:Dataset:a"}]});
    let error = refusal(&entity(&json!({"https://ex.org/speed": [instance, instance]})));
    assert!(
        matches!(&error, EntityRefusal::RepeatedInstance { attribute, dataset_id } if attribute.as_str() == "https://ex.org/speed" && dataset_id.as_str() == "urn:ngsi-ld:Dataset:a"),
        "{error:?}"
    );
}

#[test]
fn two_default_instances_are_refused() {
    let instance = json!({"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 1}]});
    let error = refusal(&entity(&json!({"https://ex.org/speed": [instance, instance]})));
    assert!(matches!(error, EntityRefusal::MultipleDefaultInstances { .. }), "{error:?}");
}

#[test]
fn an_ngsi_ld_null_in_state_is_refused_wherever_it_stands() {
    let documents = [
        entity(&json!({"https://ex.org/speed": [{"@type": [PROPERTY], ngsi("hasValue"): [{"@value": "urn:ngsi-ld:null"}]}]})),
        entity(&json!({"https://ex.org/speed": [{"@type": [RELATIONSHIP], ngsi("hasObject"): [{"@id": "urn:ngsi-ld:null"}]}]})),
        entity(&json!({"https://ex.org/speed": [{"@value": "urn:ngsi-ld:null"}]})),
        entity(&json!({"https://ex.org/speed": [{"@type": [PROPERTY], ngsi("hasValue"): [{"https://ex.org/a": [{"@value": "urn:ngsi-ld:null"}]}]}]})),
        entity(&json!({"https://ex.org/speed": [{"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 1}], ngsi("observedAt"): date_time("urn:ngsi-ld:null")}]})),
        entity(&json!({ngsi("scope"): [{"@value": "urn:ngsi-ld:null"}]})),
    ];
    for document in documents {
        let error = refusal(&document);
        assert!(
            matches!(
                error,
                EntityRefusal::ReservedNullValue { .. } | EntityRefusal::NestedNullValue { .. } | EntityRefusal::ScopeNull | EntityRefusal::NullInState { .. }
            ),
            "{document}: {error:?}"
        );
    }
}

#[test]
fn a_geometry_collection_is_refused_as_a_geoproperty_value() {
    let geometries = format!("{GEOJSON}geometries");
    let error = refusal(&entity(&json!({
        ngsi("location"): [{"@type": [GEO_PROPERTY], ngsi("hasValue"): [{"@type": [format!("{GEOJSON}GeometryCollection")], (geometries): []}]}]
    })));
    assert!(
        matches!(
            &error,
            EntityRefusal::GeoProperty {
                source: GeometryError::GeometryCollectionUnsupported,
                ..
            }
        ),
        "{error:?}"
    );
}

/// Clause 3.1 makes the empty array a Property value: the stored `hasValue: []`
/// reads as a Property holding no value and is written back as it was.
#[test]
fn a_property_holding_the_empty_array_round_trips() {
    let document = entity(&json!({"https://ex.org/tags": [property(&json!([]))]}));
    let bytes = sonic_rs::to_vec(&document).expect("JSON");
    let state = EntityState::from_slice(&bytes).expect("a stored entity");
    let value = state
        .attributes()
        .get("https://ex.org/tags")
        .and_then(|instances| instances.get(None))
        .map(|instance| instance.value().clone());
    pretty_assertions::assert_eq!(
        value,
        Some(FamilyValue::Property {
            values: Vec::new(),
            unit_code: None,
            value_type: None,
        })
    );
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// A Relationship names at least one target (clause 4.5.3.2), a
/// `VocabProperty` at least one term (clause 4.5.20.2) and a `GeoProperty` one
/// geometry (clause 4.7.1), so none of their members is read empty the way a
/// Property value is.
#[test]
fn an_empty_member_of_a_family_naming_at_least_one_item_is_refused() {
    for (family, member, shape) in [
        (RELATIONSHIP, "hasObject", MemberShape::Object),
        (VOCAB_PROPERTY, "hasVocab", MemberShape::Vocab),
        (GEO_PROPERTY, "hasValue", MemberShape::Value),
    ] {
        let error = refusal(&entity(&json!({"https://ex.org/a": [stamped(json!({"@type": [family], ngsi(member): []}))]})));
        assert!(
            matches!(error, EntityRefusal::Malformed { member: refused, .. } if refused == shape),
            "{member}: {error:?}"
        );
    }
}

#[test]
fn a_geoproperty_whose_value_is_no_geometry_is_refused() {
    for value in [
        json!([{"@value": 5}]),
        json!([{"https://ex.org/a": [{"@value": 1}]}]),
        json!([{"@type": "@json", "@value": {"type": "Point", "coordinates": [1, 2]}}]),
    ] {
        let error = refusal(&entity(&json!({ngsi("location"): [{"@type": [GEO_PROPERTY], ngsi("hasValue"): value}]})));
        assert!(
            matches!(
                error,
                EntityRefusal::GeoProperty { .. }
                    | EntityRefusal::Malformed {
                        member: MemberShape::Geometry,
                        ..
                    }
            ),
            "{value}: {error:?}"
        );
    }
}

#[test]
fn malformed_documents_are_refused_with_a_typed_refusal() {
    let cases = [
        (json!({"@id": 5}), "id"),
        (json!([]), "root"),
        (json!([{"@id": "urn:a:b", "@type": "https://ex.org/T"}]), "type"),
        (
            json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": ["https://ex.org/NotAFamily"]}]}]),
            "family",
        ),
        (
            json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [PROPERTY]}]}]),
            "missing value",
        ),
        (
            json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [RELATIONSHIP], ngsi("hasValue"): [{"@value": 1}]}]}]),
            "forbidden",
        ),
        (
            json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [RELATIONSHIP], ngsi("hasObject"): [{"@id": "urn:x:y"}], ngsi("unitCode"): [{"@value": "KMH"}]}]}]),
            "unit code",
        ),
        (
            json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 1}], ngsi("unitCode"): [{"@value": "km/h"}]}]}]),
            "unusable unit code",
        ),
        (json!([{"@id": "urn:a:b"}]), "no type"),
    ];
    for (document, case) in cases {
        let bytes = sonic_rs::to_vec(&document).expect("JSON");
        let error = EntityState::from_slice(&bytes).expect_err(case);
        let expected = match case {
            "id" => matches!(error, EntityRefusal::Syntax { .. }),
            "root" => matches!(error, EntityRefusal::Malformed { member: MemberShape::Root, .. }),
            "type" => matches!(error, EntityRefusal::TypeNotString),
            "family" => matches!(error, EntityRefusal::UnsupportedAttributeType),
            "missing value" => matches!(error, EntityRefusal::MissingValue { .. }),
            "forbidden" => matches!(error, EntityRefusal::MemberForbidden { .. }),
            "unit code" => matches!(error, EntityRefusal::UnitCodeForbidden { .. }),
            "unusable unit code" => matches!(error, EntityRefusal::UnitCodeUnusable { .. }),
            "no type" => matches!(error, EntityRefusal::MissingType),
            other => panic!("unknown case {other}"),
        };
        assert!(expected, "{case}: {error:?}");
    }
}

/// A Property whose expanded `unitCode` is `code`.
fn unit_code_document(code: &str) -> Value {
    json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [PROPERTY], ngsi("hasValue"): [{"@value": 1}], ngsi("unitCode"): [{"@value": code}]}]}])
}

/// Reference [15] pins Recommendation 20 Revision 9, so a code a later
/// revision deprecates is still a common code (clause 4.5.2.2).
#[test]
fn a_deprecated_common_code_is_admitted() {
    let document = unit_code_document("A1");
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

/// Revision 9 lists `KTM`, which Revision 17 deletes.
#[test]
fn a_deleted_common_code_is_admitted() {
    let document = unit_code_document("KTM");
    pretty_assertions::assert_eq!(round_trip(&document), document);
}

#[test]
fn a_refusal_never_echoes_the_raw_input() {
    let error = refusal(
        &json!([{"@id": "urn:a:b", "@type": ["https://ex.org/T"], "https://ex.org/a": [{"@type": [PROPERTY], ngsi("hasValue"): [{"@value": "<secret>", "@language": "not a tag!"}]}]}]),
    );
    assert!(!error.to_string().contains("<secret>"), "{error}");
    let syntax = EntityState::from_slice(br#"[{"@id": "<secret>"#).expect_err("not JSON");
    assert!(!syntax.to_string().contains("<secret>"), "{syntax}");
}

/// A `location` whose geometry node is `node`.
fn located(node: &Value) -> Value {
    entity(&json!({ngsi("location"): [stamped(json!({"@type": [GEO_PROPERTY], ngsi("hasValue"): [node]}))]}))
}

/// The expanded Point node at `(1, 2)`, with `members` beside its coordinates.
fn point_node(members: &Value) -> Value {
    let mut node = json!({"@type": [format!("{GEOJSON}Point")], COORDINATES: [{"@list": [{"@value": 1}, {"@value": 2}]}]});
    if let (Some(node), Some(members)) = (node.as_object_mut(), members.as_object()) {
        node.extend(members.iter());
    }
    node
}

/// IETF RFC 7946 sections 5 and 6.1, Annex B's `geojson:bbox` term, clause
/// 4.6.4: a stored geometry node keeps its box and its foreign members, read
/// and written back unchanged.
#[test]
fn a_stored_geometry_node_with_a_box_and_foreign_members_round_trips() {
    let bbox = format!("{GEOJSON}bbox");
    let document = located(&point_node(&json!({
        (bbox): [{"@list": [{"@value": 1}, {"@value": 2}, {"@value": 1}, {"@value": 2}]}],
        "https://uri.etsi.org/ngsi-ld/default-context/title": [{"@value": "plot 7"}]
    })));
    pretty_assertions::assert_eq!(round_trip(&document), document);

    let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity");
    let (_, instance) = state
        .attributes()
        .get(ngsi("location"))
        .and_then(|member| member.default_instance())
        .expect("the location");
    let Some(GeoValue::Geometry(geometry)) = instance.value().geometry() else {
        panic!("a geometry node");
    };
    let members = geometry.members().expect("the members are kept");
    pretty_assertions::assert_eq!(members.bbox().map(|bbox| bbox.ordinates().collect::<Vec<_>>()), Some(vec![1.0, 2.0, 1.0, 2.0]));
    pretty_assertions::assert_eq!(
        members.foreign().keys().map(ExpandedValueName::as_str).collect::<Vec<_>>(),
        vec!["https://uri.etsi.org/ngsi-ld/default-context/title"]
    );
}

/// RFC 7946 section 5: a box of three numbers is no box.
#[test]
fn a_stored_box_of_three_numbers_is_refused() {
    let bbox = format!("{GEOJSON}bbox");
    let document = located(&point_node(&json!({(bbox): [{"@list": [{"@value": 1}, {"@value": 2}, {"@value": 3}]}]})));
    let refused = refusal(&document);
    assert!(
        matches!(
            refused,
            EntityRefusal::GeoProperty {
                source: GeometryError::InvalidBbox(BoundingBoxError::Length { members: 3 }),
                ..
            }
        ),
        "{refused:?}"
    );
}

/// Clause 4.5.0: entity state holds the NGSI-LD Null nowhere, a foreign
/// member of a geometry included.
#[test]
fn a_null_inside_a_foreign_member_is_refused() {
    for foreign in [
        json!([{"@value": "urn:ngsi-ld:null"}]),
        json!([{"https://ex.org/k": [{"@value": "urn:ngsi-ld:null"}]}]),
    ] {
        let document = located(&point_node(&json!({"https://ex.org/title": foreign})));
        let refused = refusal(&document);
        assert!(
            matches!(refused, EntityRefusal::NullBesideData { .. } | EntityRefusal::NullInState { .. }),
            "{foreign}: {refused:?}"
        );
    }
}

/// A geometry node holds one box.
#[test]
fn two_box_members_are_refused() {
    let bbox = format!(r#""{GEOJSON}bbox": [{{"@list": [{{"@value": 1}}, {{"@value": 2}}, {{"@value": 1}}, {{"@value": 2}}]}}]"#);
    let text = format!(
        r#"[{{"@id": "urn:ngsi-ld:Building:1", "@type": ["https://ex.org/Building"], "{location}": [{{"@type": ["{GEO_PROPERTY}"], "{value}": [{{"@type": ["{GEOJSON}Point"], "{COORDINATES}": [{{"@list": [{{"@value": 1}}, {{"@value": 2}}]}}], {bbox}, {bbox}}}]}}]}}]"#,
        location = ngsi("location"),
        value = ngsi("hasValue"),
    );
    let refused = EntityState::from_slice(text.as_bytes()).expect_err("two boxes");
    assert!(
        matches!(
            refused,
            EntityRefusal::Malformed {
                member: MemberShape::Geometry,
                ..
            }
        ),
        "{refused:?}"
    );
}

/// Clause 4.4, Annex B: a geometry's `id` expands to the `@id` of its node,
/// which the stored geometry node keeps and writes back unchanged.
#[test]
fn a_stored_geometry_node_with_an_identifier_round_trips() {
    let document = located(&point_node(&json!({"@id": "urn:ngsi-ld:Geometry:1"})));
    pretty_assertions::assert_eq!(round_trip(&document), document);

    let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity");
    let (_, instance) = state
        .attributes()
        .get(ngsi("location"))
        .and_then(|member| member.default_instance())
        .expect("the location");
    let Some(GeoValue::Geometry(geometry)) = instance.value().geometry() else {
        panic!("a geometry node");
    };
    let members = geometry.members().expect("the identifier is kept");
    pretty_assertions::assert_eq!(members.id().map(NodeId::as_str), Some("urn:ngsi-ld:Geometry:1"));
    assert!(members.bbox().is_none() && members.foreign().is_empty(), "{members:?}");
}

/// Clause 4.5.0: the NGSI-LD Null as a geometry's `@id` stands beside the
/// positions of a geometry that is replaced whole, so it deletes nothing.
#[test]
fn a_null_identifier_of_a_geometry_node_is_refused() {
    let refused = refusal(&located(&point_node(&json!({"@id": "urn:ngsi-ld:null"}))));
    assert!(matches!(refused, EntityRefusal::NullBesideData { .. }), "{refused:?}");
}

/// JSON-LD 1.1 node objects: an `@id` is one string.
#[test]
fn a_geometry_identifier_that_is_no_string_is_refused() {
    for id in [json!(7), json!(["urn:ngsi-ld:Geometry:1"]), json!({"@value": "urn:ngsi-ld:Geometry:1"})] {
        let refused = refusal(&located(&point_node(&json!({"@id": id}))));
        assert!(matches!(refused, EntityRefusal::Syntax { .. }), "{id}: {refused:?}");
    }
}

/// A geometry node holds one identifier.
#[test]
fn two_geometry_identifiers_are_refused() {
    let text = format!(
        r#"[{{"@id": "urn:ngsi-ld:Building:1", "@type": ["https://ex.org/Building"], "{location}": [{{"@type": ["{GEO_PROPERTY}"], "{value}": [{{"@id": "urn:ngsi-ld:Geometry:1", "@type": ["{GEOJSON}Point"], "{COORDINATES}": [{{"@list": [{{"@value": 1}}, {{"@value": 2}}]}}], "@id": "urn:ngsi-ld:Geometry:2"}}]}}]}}]"#,
        location = ngsi("location"),
        value = ngsi("hasValue"),
    );
    let refused = EntityState::from_slice(text.as_bytes()).expect_err("two identifiers");
    assert!(
        matches!(
            refused,
            EntityRefusal::Malformed {
                member: MemberShape::Geometry,
                ..
            }
        ),
        "{refused:?}"
    );
}
