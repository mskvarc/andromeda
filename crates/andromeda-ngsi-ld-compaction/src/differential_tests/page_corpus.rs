//! A page of entities as a list view reads them: Vehicles and GTFS trips whose
//! attributes recur from entity to entity with varying values, written as a
//! client writes them, expanded and stamped as a create stores them.
//!
//! A Vehicle carries a `speed` with `unitCode` and `observedAt`, `heading`,
//! `status`, a `name` `LanguageProperty` in two languages that vary, a Point
//! `location`, a `refRoute` Relationship and a `fleet` Property holding a JSON
//! object with a `reliability` sub-Property. Every Vehicle varies one of
//! these: `speed` as two datasets, a `JsonProperty`, a `refRoute` with
//! `objectType`, a `VocabProperty` and a `ListProperty`, a sub-Property of a
//! sub-Property and a `refRoute` naming an IRI a test context makes a term, a
//! third language and `@none`. A trip carries three Properties and three
//! Relationships with `objectType`.

use crate::differential_tests::corpus::{StoredDocument, Written, core, stamped};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value, json};

/// How many Vehicles the page holds.
const VEHICLES: usize = 12;

/// How many trips the page holds.
const TRIPS: usize = 8;

/// The Route IRI the `reference-shapes` context names with a term.
pub(crate) const TERM_ROUTE: &str = "https://uri.etsi.org/ngsi-ld/default-context/RouteA";

/// The `status` of each Vehicle, in turn.
const STATUSES: [&str; 3] = ["moving", "stopped", "parked"];

/// The second language of each Vehicle's `name`, in turn.
const LANGUAGES: [&str; 3] = ["sk", "de", "hu"];

/// The page, Vehicles first.
pub(crate) async fn page_documents(engine: &JsonLdEngine) -> Vec<StoredDocument> {
    let vehicles = (0..VEHICLES).map(|index| core("vehicle", vehicle(index)));
    let trips = (0..TRIPS).map(|index| core("trip", trip(index)));
    stamped(engine, vehicles.chain(trips).collect::<Vec<Written>>()).await
}

/// The Vehicle at `index` of the page.
fn vehicle(index: usize) -> Value {
    let language = LANGUAGES[index % LANGUAGES.len()];
    let status = STATUSES[index % STATUSES.len()];
    let longitude = 17.1 + 0.01 * f64::from(u8::try_from(index).expect("a small index"));
    let mut vehicle = json!({
        "id": format!("urn:ngsi-ld:Vehicle:page-{index}"),
        "type": "Vehicle",
        "speed": {"type": "Property", "value": 40 + index, "unitCode": "KMH", "observedAt": "2025-03-01T10:00:00Z"},
        "heading": {"type": "Property", "value": (index * 30) % 360},
        "status": {"type": "Property", "value": status},
        "name": {"type": "LanguageProperty", "languageMap": {"en": format!("Bus {index}"), language: format!("Autobus {index}")}},
        "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [longitude, 48.15]}},
        "refRoute": {"type": "Relationship", "object": format!("urn:ngsi-ld:Route:r{}", index % 4)},
        "fleet": {
            "type": "Property",
            "value": {"operator": "DPB", "depot": format!("D{}", index % 2), "size": 12},
            "reliability": {"type": "Property", "value": 0.9}
        }
    });
    let variation = match index % 6 {
        1 => json!({"speed": [
            {"type": "Property", "value": 41, "datasetId": "urn:ngsi-ld:Dataset:gps", "unitCode": "KMH", "observedAt": "2025-03-01T10:00:00Z"},
            {"type": "Property", "value": 42.5, "datasetId": "urn:ngsi-ld:Dataset:obd", "observedAt": "2025-03-01T10:00:01Z"}
        ]}),
        2 => json!({
            "config": {"type": "JsonProperty", "json": {"doors": [1, 2], "ramp": null}},
            "refRoute": {"type": "Relationship", "object": "urn:ngsi-ld:Route:r2", "objectType": "Route"}
        }),
        3 => json!({
            "category": {"type": "VocabProperty", "vocab": "bus"},
            "stops": {"type": "ListProperty", "valueList": [3, 5, 8]}
        }),
        4 => json!({
            "fleet": {
                "type": "Property",
                "value": {"operator": "DPB"},
                "reliability": {
                    "type": "Property", "value": 0.8,
                    "assessedBy": {"type": "Relationship", "object": "urn:ngsi-ld:Person:assessor", "method": {"type": "Property", "value": "audit"}}
                }
            },
            "refRoute": {"type": "Relationship", "object": TERM_ROUTE, "objectType": "Route"}
        }),
        5 => json!({
            "name": {"type": "LanguageProperty", "languageMap": {"en": "Night bus", "fr": "Bus de nuit", "@none": "N1"}},
            "speed": {"type": "Property", "value": 12, "unitCode": "KMH", "valueType": "https://schema.org/Number"}
        }),
        _ => json!({}),
    };
    if let (Some(members), Some(changes)) = (vehicle.as_object_mut(), variation.as_object()) {
        changes.iter().for_each(|(name, change)| {
            members.insert(name, change.clone());
        });
    }
    vehicle
}

/// The trip at `index` of the page.
fn trip(index: usize) -> Value {
    json!({
        "id": format!("urn:ngsi-ld:GtfsTrip:t{index}"),
        "type": "GtfsTrip",
        "headSign": {"type": "Property", "value": "Centrum"},
        "direction": {"type": "Property", "value": index % 2},
        "shortName": {"type": "Property", "value": format!("Trip {index}")},
        "hasRoute": {"type": "Relationship", "object": format!("urn:ngsi-ld:GtfsRoute:r{}", index % 3), "objectType": "GtfsRoute"},
        "hasService": {"type": "Relationship", "object": "urn:ngsi-ld:GtfsService:weekday", "objectType": "GtfsService"},
        "hasShape": {"type": "Relationship", "object": format!("urn:ngsi-ld:GtfsShape:s{index}"), "objectType": "GtfsShape"}
    })
}
