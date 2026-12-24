//! The query languages read over a decoded state (clauses 4.9, 4.10, 4.19).

use crate::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geometry::Geometry, position::Position};
use andromeda_ngsi_ld_query::{
    filter::{
        Filter,
        language_matching::LanguageMatching,
        reading::{
            filter_reading::FilterReading,
            source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
        },
    },
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::Written,
    namespace_expander::EXAMPLE_NAMESPACE,
    scope::scope_query::ScopeQuery,
};
use andromeda_ngsi_ld_query_evaluation::{
    geo_query::geo_query_matches,
    q::filter_run::filter_holds,
    queried_entity::{linked_entities::NoLinkedEntities, scoped_entity::ScopedEntity},
    scope_query::scope_query_matches,
};
use sonic_rs::{Value, json};
use std::sync::Arc;

const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";
const RELATIONSHIP: &str = "https://uri.etsi.org/ngsi-ld/Relationship";
const GEO_PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/GeoProperty";
const DATE_TIME: &str = "https://uri.etsi.org/ngsi-ld/DateTime";

/// Decode a stored document into a state.
fn state(document: &Value) -> EntityState {
    EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored entity decodes")
}

/// A vehicle with a value of every JSON scalar type, a Relationship and a
/// Property holding raw JSON.
fn vehicle() -> Value {
    json!([{
        "@id": "urn:ngsi-ld:Vehicle:A1",
        "@type": ["https://example.com/Vehicle"],
        "https://example.com/speed": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]}],
        "https://example.com/temperature": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 23.5}]}],
        "https://example.com/brandName": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "Mercedes"}]}],
        "https://example.com/isParked": [{
            "@type": [RELATIONSHIP],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:OffStreetParking:Downtown1"}]
        }],
        "https://example.com/active": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": true}]}],
        "https://example.com/address": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@type": "@json", "@value": {"city": "Berlin", "country": "DE"}}]
        }],
        "https://example.com/reading": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "0.100000000000000005", "@type": "http://www.w3.org/2001/XMLSchema#decimal"}]
        }]
    }])
}

/// An entity of every attribute family, with a sub-attribute on a
/// Relationship and on a `LanguageProperty`.
fn rich() -> Value {
    json!([{
        "@id": "urn:ngsi-ld:Device:1",
        "@type": ["https://example.com/Device"],
        "https://example.com/temperature": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 21}],
            "https://uri.etsi.org/ngsi-ld/observedAt": [{"@type": DATE_TIME, "@value": "2024-06-01T00:00:00Z"}]
        }],
        "https://example.com/description": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/LanguageProperty"],
            "https://uri.etsi.org/ngsi-ld/hasLanguageMap": [{"@language": "en", "@value": "Door"}, {"@language": "de", "@value": "Tuer"}],
            "https://example.com/source": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 5}]}]
        }],
        "https://example.com/tags": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}, {"@value": 2}, {"@value": 3}]
        }],
        "https://example.com/colors": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/ListProperty"],
            "https://uri.etsi.org/ngsi-ld/hasValueList": [{"@list": [{"@value": "red"}, {"@value": "blue"}]}]
        }],
        "https://example.com/parts": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/ListRelationship"],
            "https://uri.etsi.org/ngsi-ld/hasObjectList": [{"@list": [{"@id": "urn:ngsi-ld:Part:1"}, {"@id": "urn:ngsi-ld:Part:2"}]}]
        }],
        "https://example.com/gender": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/VocabProperty"],
            "https://uri.etsi.org/ngsi-ld/hasVocab": [{"@id": "https://example.com/Male"}, {"@id": "https://example.com/Other"}]
        }],
        "https://example.com/owner": [{
            "@type": [RELATIONSHIP],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:Person:42"}],
            "https://example.com/since": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 2020}]}]
        }],
        "https://example.com/myJson": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/JsonProperty"],
            "https://uri.etsi.org/ngsi-ld/hasJSON": [{"@type": "@json", "@value": {"city": "Berlin"}}]
        }]
    }])
}

/// Two `datasetId` instances carrying the members a `.` segment can name, and
/// a structured value with a member holding the empty array and one holding a
/// node.
fn instance_members() -> Value {
    json!([{
        "@id": "urn:ngsi-ld:Sensor:1",
        "@type": ["https://example.com/Sensor"],
        "https://example.com/temperature": [
            {
                "@type": [PROPERTY],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 21}],
                "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": "urn:ngsi-ld:Dataset:a"}],
                "https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "CEL"}],
                "https://uri.etsi.org/ngsi-ld/createdAt": [{"@type": DATE_TIME, "@value": "2024-06-01T10:00:00.000000Z"}]
            },
            {
                "@type": [PROPERTY],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 35}],
                "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": "urn:ngsi-ld:Dataset:b"}]
            }
        ],
        "https://example.com/address": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{
                "https://example.com/city": [{"@value": "Berlin"}],
                "https://example.com/extra": [{"@type": "@json", "@value": {"floor": 3}}],
                "https://example.com/tags": [],
                "https://example.com/wing": [{"https://example.com/level": [{"@value": 1}]}]
            }]
        }],
        "https://uri.etsi.org/ngsi-ld/location": [{
            "@type": [GEO_PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{
                "@type": ["https://purl.org/geojson/vocab#Point"],
                "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 13.4}, {"@value": 52.5}]}]
            }]
        }],
        "https://example.com/reading": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "5"}],
            "https://uri.etsi.org/ngsi-ld/hasValueType": [{"@id": "https://example.com/String"}]
        }],
        "https://example.com/feeds": [{
            "@type": [RELATIONSHIP],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:Device:1"}],
            "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": "https://example.com/Device"}]
        }],
        "https://example.com/serves": [{
            "@type": [RELATIONSHIP],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:Device:2"}],
            "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": "https://example.com/Device"}, {"@id": "https://example.com/Gauge"}]
        }]
    }])
}

/// Properties holding JSON literals (clause 4.5.2), and a time value object
/// outside a literal beside the same object inside one.
fn json_literals() -> Value {
    let literal = |held: Value| json!([{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@type": "@json", "@value": held}]}]);
    json!([{
        "@id": "urn:ngsi-ld:Gauge:1",
        "@type": ["https://example.com/Gauge"],
        "https://example.com/level": literal(json!(5)),
        "https://example.com/pair": literal(json!([1, 2])),
        "https://example.com/label": literal(json!("abc")),
        "https://example.com/stamped": literal(json!({"@type": DATE_TIME, "@value": "2024-01-15T12:00:00Z"})),
        "https://example.com/termed": literal(json!({"@type": "DateTime", "@value": "2024-01-15T12:00:00Z"})),
        "https://example.com/seen": [{
            "@type": [PROPERTY],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@type": DATE_TIME, "@value": "2024-01-15T12:00:00Z"}]
        }]
    }])
}

/// A stored document fixture.
type Fixture = fn() -> Value;

/// The Query Terms over [`vehicle`], with the answer clause 4.9 gives.
fn vehicle_cases() -> Vec<(&'static str, bool)> {
    vec![
        ("\"https://example.com/speed\"", true),
        ("\"https://example.com/nonexistent\"", false),
        ("\"https://example.com/speed\">50", true),
        ("\"https://example.com/speed\">100", false),
        ("\"https://example.com/speed\"==80", true),
        ("\"https://example.com/speed\"!=50", true),
        ("\"https://example.com/speed\"==\"80\"", false),
        ("\"https://example.com/speed\"!=\"80\"", true),
        ("\"https://example.com/speed\"~=\"8.*\"", false),
        ("\"https://example.com/temperature\"==23.5", true),
        ("\"https://example.com/reading\"==0.100000000000000005", true),
        ("\"https://example.com/reading\"==\"0.100000000000000005\"", false),
        ("\"https://example.com/reading\"==0.100000000000000004", false),
        ("\"https://example.com/brandName\"==\"Mercedes\"", true),
        ("\"https://example.com/brandName\"!=70..90", true),
        ("\"https://example.com/brandName\"==\"BMW\",\"Mercedes\"", true),
        ("\"https://example.com/brandName\"~=\"Merc.*\"", true),
        ("\"https://example.com/brandName\"!~=\"BMW.*\"", true),
        ("\"https://example.com/isParked\"==\"urn:ngsi-ld:OffStreetParking:Downtown1\"", true),
        ("\"https://example.com/isParked\">\"a\"", false),
        ("\"https://example.com/active\"==true", true),
        ("\"https://example.com/active\"!=5", true),
        ("\"https://example.com/speed\"==70..90", true),
        ("\"https://example.com/speed\">100|\"https://example.com/brandName\"==\"Mercedes\"", true),
        ("\"https://example.com/speed\">100;\"https://example.com/brandName\"==\"Mercedes\"", false),
        ("\"https://example.com/address\"[city]==\"Berlin\"", true),
        ("\"https://example.com/address\"[city]==\"Paris\"", false),
    ]
}

/// The Query Terms over [`rich`], with the answer clause 4.9 gives.
fn rich_cases() -> Vec<(&'static str, bool)> {
    vec![
        (
            "\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/observedAt\">2024-01-01T00:00:00Z",
            true,
        ),
        ("\"https://example.com/description\"", true),
        ("\"https://example.com/description\"==\"Tuer\"", true),
        ("\"https://example.com/description\"!=\"Tuer\"", false),
        ("\"https://example.com/description\"~=\"Do.*\"", true),
        ("\"https://example.com/description\"!~=\"rot.*\"", true),
        ("\"https://example.com/description\"[en]==\"Door\"", true),
        ("\"https://example.com/description\"[en]==\"Tuer\"", false),
        ("\"https://example.com/description\"[de]==\"Tuer\"", true),
        ("\"https://example.com/description\"[en]!=\"Tuer\"", true),
        ("\"https://example.com/description\"[fr]!=\"Door\"", true),
        ("\"https://example.com/description\"[de]~=\"Tu.*\"", true),
        ("\"https://example.com/description\"[en]", true),
        ("\"https://example.com/description\"[fr]", false),
        ("\"https://example.com/tags\"==3", true),
        ("\"https://example.com/tags\"!=3", false),
        ("\"https://example.com/colors\"==\"blue\"", true),
        ("\"https://example.com/colors\"~=\"re.*\"", false),
        ("\"https://example.com/parts\"==\"urn:ngsi-ld:Part:2\"", true),
        ("\"https://example.com/parts\"!=\"urn:ngsi-ld:Part:1\"", false),
        ("\"https://example.com/parts\">\"urn:ngsi-ld:Part:0\"", false),
        ("\"https://example.com/gender\"==\"https://example.com/Other\"", true),
        ("\"https://example.com/gender\"!=\"https://example.com/Male\"", false),
        ("\"https://example.com/owner\"~=\"urn:.*\"", false),
        ("\"https://example.com/owner\".\"https://example.com/since\"==2020", true),
        ("\"https://example.com/description\".\"https://example.com/source\"==5", true),
        ("\"https://example.com/myJson\"[city]==\"Berlin\"", true),
        // Each name after the first is a sub-Property or a sub-Relationship
        // (clause 4.9), and a family's value member is neither.
        ("\"https://example.com/owner\".\"https://uri.etsi.org/ngsi-ld/hasObject\"", false),
        (
            "\"https://example.com/owner\".\"https://uri.etsi.org/ngsi-ld/hasObject\"==\"urn:ngsi-ld:Person:42\"",
            false,
        ),
        (
            "\"https://example.com/owner\".\"https://uri.etsi.org/ngsi-ld/hasObject\"!=\"urn:ngsi-ld:Person:1\"",
            false,
        ),
        ("\"https://example.com/description\".\"https://uri.etsi.org/ngsi-ld/hasLanguageMap\"", false),
        ("\"https://example.com/colors\".\"https://uri.etsi.org/ngsi-ld/hasValueList\"", false),
        ("\"https://example.com/parts\".\"https://uri.etsi.org/ngsi-ld/hasObjectList\"", false),
        ("\"https://example.com/myJson\".\"https://uri.etsi.org/ngsi-ld/hasJSON\"", false),
        ("\"https://example.com/gender\".\"https://uri.etsi.org/ngsi-ld/hasVocab\"", false),
    ]
}

/// The Query Terms over [`instance_members`], with the answer clause 4.9 gives.
fn instance_members_cases() -> Vec<(&'static str, bool)> {
    vec![
        (
            "\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/datasetId\"==\"urn:ngsi-ld:Dataset:b\"",
            true,
        ),
        (
            "\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/datasetId\"==\"urn:ngsi-ld:Dataset:c\"",
            false,
        ),
        ("\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/unitCode\"==\"CEL\"", true),
        (
            "\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/createdAt\">2024-06-01T09:00:00Z",
            true,
        ),
        (
            "\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/createdAt\">2024-06-01T11:00:00Z",
            false,
        ),
        ("\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/modifiedAt\"", false),
        ("\"https://example.com/temperature\">30", true),
        ("\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/hasValue\">30", false),
        ("\"https://example.com/address\"[\"https://example.com/city\"]==\"Berlin\"", true),
        (
            "\"https://example.com/address\".\"https://uri.etsi.org/ngsi-ld/hasValue\".\"https://example.com/city\"==\"Berlin\"",
            false,
        ),
        ("\"https://example.com/address\"[\"https://example.com/postcode\"]", false),
        ("\"https://example.com/address\"[\"https://example.com/postcode\"]!=\"x\"", false),
        ("\"https://example.com/address\"[\"https://example.com/tags\"]", true),
        ("\"https://example.com/address\"[\"https://example.com/tags\"]!=\"x\"", true),
        ("\"https://example.com/address\"[\"https://example.com/tags\"]==\"x\"", false),
        ("\"https://example.com/address\"[\"https://example.com/wing\"]", true),
        ("\"https://example.com/address\"[\"https://example.com/wing\"]!=\"x\"", true),
        ("\"https://example.com/address\"[\"https://example.com/wing\"]==1", false),
        (
            "\"https://example.com/address\"[\"https://example.com/wing\".\"https://example.com/level\"]==1",
            true,
        ),
        // Clause 4.7.2: a geometry written as a string is held as the
        // geometry it encodes, so its text is no value `q` compares with, and
        // a trailing path reads the geometry object.
        (
            "\"https://uri.etsi.org/ngsi-ld/location\"==\"{\\\"type\\\":\\\"Point\\\",\\\"coordinates\\\":[13.4,52.5]}\"",
            false,
        ),
        ("\"https://uri.etsi.org/ngsi-ld/location\"[type]==\"Point\"", true),
        ("\"https://example.com/temperature\".\"https://uri.etsi.org/ngsi-ld/instanceId\"", false),
        ("\"https://example.com/address\".\"https://uri.etsi.org/ngsi-ld/datasetId\"", false),
        (
            "\"https://example.com/reading\".\"https://uri.etsi.org/ngsi-ld/hasValueType\"==\"https://example.com/String\"",
            true,
        ),
        (
            "\"https://example.com/reading\".\"https://uri.etsi.org/ngsi-ld/hasValueType\"!=\"https://example.com/String\"",
            false,
        ),
        (
            "\"https://example.com/feeds\".\"https://uri.etsi.org/ngsi-ld/hasObjectType\"==\"https://example.com/Device\"",
            true,
        ),
        (
            "\"https://example.com/serves\".\"https://uri.etsi.org/ngsi-ld/hasObjectType\"==\"https://example.com/Gauge\"",
            true,
        ),
        (
            "\"https://example.com/serves\".\"https://uri.etsi.org/ngsi-ld/hasObjectType\"!=\"https://example.com/Device\"",
            false,
        ),
        (
            "\"https://example.com/serves\".\"https://uri.etsi.org/ngsi-ld/hasObjectType\"~=\"Gauge\"",
            false,
        ),
    ]
}

/// The Query Terms over [`json_literals`], with the answer clause 4.9 gives.
///
/// The target value data type of a JSON literal is the type of the JSON it
/// holds, and that JSON is opaque data (JSON-LD 1.1 expansion algorithm step
/// 13.6, clause 4.5.24.2), so a time value object inside a literal is an
/// object no time operand compares with, while the same object outside one is
/// the instant it declares.
fn json_literals_cases() -> Vec<(&'static str, bool)> {
    vec![
        ("\"https://example.com/level\"==5", true),
        ("\"https://example.com/level\">3", true),
        ("\"https://example.com/level\"!=5", false),
        ("\"https://example.com/level\"==\"5\"", false),
        ("\"https://example.com/pair\"==1", true),
        ("\"https://example.com/pair\">0", false),
        ("\"https://example.com/label\"~=\"^ab\"", true),
        ("\"https://example.com/label\"!~=\"^ab\"", false),
        ("\"https://example.com/stamped\"==2024-01-15T12:00:00Z", false),
        ("\"https://example.com/stamped\">2024-01-01T00:00:00Z", false),
        ("\"https://example.com/stamped\"!=2024-01-15T12:00:00Z", true),
        ("\"https://example.com/termed\"==2024-01-15T12:00:00Z", false),
        ("\"https://example.com/termed\"<2025-01-01T00:00:00Z", false),
        ("\"https://example.com/seen\"==2024-01-15T12:00:00Z", true),
        ("\"https://example.com/seen\">2024-01-01T00:00:00Z", true),
    ]
}

/// Every Query Term with the fixture it is evaluated over and the answer
/// clause 4.9 gives.
fn cases() -> Vec<(Fixture, Vec<(&'static str, bool)>)> {
    vec![
        (vehicle, vehicle_cases()),
        (rich, rich_cases()),
        (instance_members, instance_members_cases()),
        (json_literals, json_literals_cases()),
    ]
}

/// Clause 4.9: every Query Term reads the decoded state as the clause answers
/// it.
#[test]
fn the_state_reading_answers_every_query_term_as_clause_4_9_does() {
    for (fixture, terms) in cases() {
        let entity = state(&fixture());
        for (q, expected) in terms {
            let expr = q
                .parse::<Filter<Written>>()
                .expect("the Query Term parses")
                .into_expanded()
                .expect("absolute names");
            pretty_assertions::assert_eq!(
                filter_holds(&FilterReading::of(&expr, LanguageMatching::TagEquality), &entity, NoLinkedEntities),
                expected,
                "{q}"
            );
        }
    }
}

/// Clause 4.9: a bare attribute path matches an entity that "define[s] the
/// target element ... regardless of any target value", so a structured
/// Property value and a geometry satisfy it.
#[test]
fn a_bare_path_holds_for_a_structured_value_and_a_geometry() {
    let mut document = instance_members();
    document[0]["https://example.com/site"] = json!([{
        "@type": [GEO_PROPERTY],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{
            "@type": ["https://purl.org/geojson/vocab#Point"],
            "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 13.4}, {"@value": 52.5}]}]
        }]
    }]);
    let entity = state(&document);
    for q in ["\"https://example.com/address\"", "\"https://example.com/site\""] {
        let expr = q
            .parse::<Filter<Written>>()
            .expect("the Query Term parses")
            .into_expanded()
            .expect("absolute names");
        assert!(
            filter_holds(&FilterReading::of(&expr, LanguageMatching::TagEquality), &entity, NoLinkedEntities),
            "{q}"
        );
    }
}

/// A point at the given longitude and latitude.
fn point(longitude: f64, latitude: f64) -> Geometry {
    Geometry::new(GeometryForm::Point(Position::try_new(longitude, latitude, None).expect("a CRS84 position")))
}

/// Clause 4.10: a geo-query matches the geometry the state holds, and a
/// Property holds none.
#[test]
fn a_geo_query_reads_every_geometry_the_state_holds() {
    let entity = state(&instance_members());
    let near = |longitude, latitude| {
        CompiledGeoQuery::new(
            "near;maxDistance==1000".parse().expect("a georel"),
            point(longitude, latitude),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("an attribute name"),
        )
    };
    assert!(geo_query_matches(&near(13.4, 52.5), &entity));
    assert!(!geo_query_matches(&near(2.35, 48.85), &entity));
    let mut elsewhere = near(13.4, 52.5);
    elsewhere.geoproperty = "https://example.com/address".parse().expect("an attribute name");
    assert!(!geo_query_matches(&elsewhere, &entity), "a Property holds no geometry");
}

/// Clause 4.19: a scope query reads the scopes the state belongs to.
#[test]
fn a_scope_query_reads_the_scopes_the_state_holds() {
    let mut document = vehicle();
    document[0]["https://uri.etsi.org/ngsi-ld/scope"] = json!([{"@value": "/Madrid/Gardens"}, {"@value": "/Berlin"}]);
    let scoped = state(&document);
    assert!(scope_query_matches(
        &"/Madrid/#".parse::<ScopeQuery>().expect("a scope query"),
        (&scoped).scopes()
    ));
    assert!(scope_query_matches(
        &"/Berlin".parse::<ScopeQuery>().expect("a scope query"),
        (&scoped).scopes()
    ));
    assert!(!scope_query_matches(
        &"/Paris".parse::<ScopeQuery>().expect("a scope query"),
        (&scoped).scopes()
    ));
    assert!(!scope_query_matches(
        &"/Madrid/#".parse::<ScopeQuery>().expect("a scope query"),
        (&state(&vehicle())).scopes()
    ));
}

/// Clause 4.9 EXAMPLE 13: a hop reads the stored state of the entity the
/// Relationship's object names.
#[test]
fn a_hop_reads_the_linked_state() {
    let vehicle = state(&vehicle());
    let parking = |category: &str| {
        state(&json!([{
            "@id": "urn:ngsi-ld:OffStreetParking:Downtown1",
            "@type": ["https://example.com/OffStreetParking"],
            "https://example.com/category": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": category}]}]
        }]))
    };
    let hop = FilterReading::of(
        &EXAMPLE_NAMESPACE
            .expanded(
                "\"https://example.com/isParked\"{\"https://example.com/category\"}==\"commercial\""
                    .parse::<Filter<Written>>()
                    .expect("the Query Term parses"),
            )
            .expect("the names expand"),
        LanguageMatching::TagEquality,
    );
    let mut commercial = LinkedStates::new();
    commercial.insert(Arc::new(parking("commercial")));
    let mut residential = LinkedStates::new();
    residential.insert(Arc::new(parking("residential")));
    assert!(filter_holds(&hop, &vehicle, &commercial));
    assert!(!filter_holds(&hop, &vehicle, &residential));
    assert!(!filter_holds(&hop, &vehicle, NoLinkedEntities));
}

/// Clause 4.5.23.1: beside a hop, a Relationship reaches one of the entities it
/// names through an `objectType` where only a source holds it, and through any
/// instance where a part is stored here. The hop itself lands on none of the
/// entities it passes over.
#[test]
fn a_hop_passes_over_the_entities_judged_beside_it() {
    let parked = |object_type: Option<&str>| {
        let mut relationship = json!({"@type": [RELATIONSHIP], "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:ngsi-ld:OffStreetParking:1"}]});
        if let Some(object_type) = object_type {
            relationship["https://uri.etsi.org/ngsi-ld/hasObjectType"] = json!([{"@id": object_type}]);
        }
        state(&json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.com/Vehicle"], "https://example.com/isParked": [relationship]}]))
    };
    let (typed, untyped) = (parked(Some("https://example.com/OffStreetParking")), parked(None));
    let mut stored = LinkedStates::new();
    stored.insert(Arc::new(state(&json!([{
        "@id": "urn:ngsi-ld:OffStreetParking:1",
        "@type": ["https://example.com/OffStreetParking"],
        "https://example.com/category": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "commercial"}]}]
    }]))));
    let parking = || SourceHeldTargets::new(["urn:ngsi-ld:OffStreetParking:1".parse().expect("an identifier")]);
    let hop = FilterReading::of(
        &EXAMPLE_NAMESPACE
            .expanded("isParked{category}==\"commercial\"".parse::<Filter<Written>>().expect("the Query Term parses"))
            .expect("the names expand"),
        LanguageMatching::TagEquality,
    );
    let judged = |holders: Option<TargetHolders>| {
        hop.reaching(&|_, _| JudgedTargets {
            assembled: parking(),
            holding: holders
                .and_then(|holders| parking().map(|parking| NamedTargets::new(parking, holders)))
                .into_iter()
                .collect(),
        })
    };
    for (holders, through_typed, through_untyped) in [
        (None, false, false),
        (Some(TargetHolders::Sources), true, false),
        (Some(TargetHolders::StoreAndSources), true, true),
    ] {
        assert_eq!(filter_holds(&judged(holders), &typed, &stored), through_typed, "{holders:?}");
        assert_eq!(filter_holds(&judged(holders), &untyped, &stored), through_untyped, "{holders:?}");
    }
    assert!(filter_holds(&hop, &untyped, &stored), "the hop as written lands on the stored part");
}
