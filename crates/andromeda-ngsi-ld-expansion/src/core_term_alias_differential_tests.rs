//! A member written under a user term for a core term is stored as JSON-LD
//! 1.1 expansion reads it under the request's `@context` (clause 5.5.7), on
//! the typed walk and on the processor route alike, through every entry point
//! a written entity reaches expansion by.
//!
//! Each row writes one core member under a term `t` whose definition is one
//! kind: the core term's IRI alone, a type mapping (`@json`, a datatype, `@id`,
//! `@vocab`, `@none`), a language or a direction, `null` for either under a
//! context default, a container, a property-scoped context, `@reverse` or
//! `@nest`. The broker reads the body and expands it as each entry point does
//! (Create, a patch, a merge, the clause 5.6.4 attribute fragment, a peer's
//! Temporal Evolution, a notified entity); the processor expands the body as
//! written. Both store the same document, or both refuse it with
//! `BadRequestData`, and where both refuse the expanded document they refuse
//! it alike. A row whose value is read otherwise under the core term itself
//! is a difference of the core reading, not of the term, and is compared
//! under the core term to show it is the same difference. A batch item is
//! read by the Create reader and expanded as Create expands an entity, so the
//! Create rows stand for it.

use crate::{
    attribute_fragment::AttributeFragment,
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    normalization::Normalization,
    processor_decoding::{decode_attribute_fragment, decode_entity, decode_temporal},
    received_state::ReceivedRefusal,
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_entity::{document::EntityDocument, refusal::EntityRefusal};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    attribute::{instance::AttributeValue, merge_member::MergeMember, written_attribute::WrittenAttribute},
    entity::{Entity, EntityPatch},
    entity_system_times::EntitySystemTimes,
    request_body::RequestBody,
    temporal::{temporal_document::TemporalDocument, temporal_entity::TemporalEntity},
};
use serde_json::{Value, json, value::RawValue};
use std::mem;

/// The NGSI-LD core vocabulary every core IRI below starts with.
const NGSI: &str = "https://uri.etsi.org/ngsi-ld/";

/// The definition kinds of the term `t`, by name, as a definition for `iri`.
fn kinds(iri: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("plain", json!(iri)),
        ("json", json!({"@id": iri, "@type": "@json"})),
        ("json-set", json!({"@id": iri, "@type": "@json", "@container": "@set"})),
        ("datatype", json!({"@id": iri, "@type": "https://example.org/Celsius"})),
        ("language", json!({"@id": iri, "@language": "fr"})),
        ("direction", json!({"@id": iri, "@direction": "rtl"})),
        ("language-direction", json!({"@id": iri, "@language": "fr", "@direction": "rtl"})),
        ("id", json!({"@id": iri, "@type": "@id"})),
        ("vocab", json!({"@id": iri, "@type": "@vocab"})),
        ("none", json!({"@id": iri, "@type": "@none"})),
        ("set", json!({"@id": iri, "@container": "@set"})),
        ("c-language", json!({"@id": iri, "@container": "@language"})),
        ("c-list", json!({"@id": iri, "@container": "@list"})),
        ("c-index", json!({"@id": iri, "@container": "@index"})),
        ("c-id", json!({"@id": iri, "@container": "@id"})),
        ("c-type", json!({"@id": iri, "@container": "@type"})),
        ("c-graph", json!({"@id": iri, "@container": "@graph"})),
        (
            "scoped",
            json!({"@id": iri, "@context": {"x": "https://example.org/x", "Celsius": "https://example.org/Celsius", "Building": "https://example.org/Building"}}),
        ),
        ("scoped-vocab", json!({"@id": iri, "@context": {"@vocab": "https://example.org/v/"}})),
        ("reverse", json!({"@reverse": iri})),
        ("nest", json!({"@id": iri, "@nest": "@nest"})),
    ]
}

/// Where a core member stands in an entity: its core name, its IRI, the
/// values written, and the entity holding a value under a key.
struct Position {
    /// The core term.
    core: &'static str,
    /// The core term's IRI.
    iri: String,
    /// The values written under the term.
    values: Vec<Value>,
    /// The entity holding a value under a key.
    body: fn(&str, &Value) -> Value,
}

/// An entity holding `members` beside its `id` and `type`.
fn entity(members: &Value) -> Value {
    let mut body = json!({"id": "urn:ngsi-ld:Thing:alias", "type": "Thing"});
    for (name, value) in members.as_object().expect("an object") {
        body[name] = value.clone();
    }
    body
}

/// An attribute `a` holding `value` under `key` beside `members`.
fn attribute(members: Value, key: &str, value: &Value) -> Value {
    let mut attribute = members;
    attribute[key] = value.clone();
    entity(&json!({"a": attribute}))
}

/// Every position the corpus writes a core member at, with how a row there is
/// compared.
fn positions() -> Vec<(Position, Comparison)> {
    value_positions()
        .into_iter()
        .chain(sub_attribute_positions())
        .chain(member_positions())
        .map(|position| (position, Comparison::Whole))
        .chain(typeless_positions().into_iter().map(|position| (position, Comparison::FamilyImplied)))
        .collect()
}

/// How the stored documents of a row are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comparison {
    /// Whole.
    Whole,
    /// Without the family of each instance: the processor reads an instance
    /// written with no `type` as declaring none, where the typed read gives it
    /// the family its value member implies, which the processor's own route
    /// then writes.
    FamilyImplied,
}

/// The value members of the attribute families.
fn value_positions() -> Vec<Position> {
    vec![
        Position {
            core: "value",
            iri: format!("{NGSI}hasValue"),
            values: vec![
                json!([1]),
                json!({"code": "a"}),
                json!("bonjour"),
                json!(21),
                json!("urn:x"),
                json!("Celsius"),
                json!([1, 2]),
                json!({"fr": "bonjour", "en": "hello"}),
                json!({"k1": 1, "k2": 2}),
                json!({"urn:a": {"https://example.org/p": 1}}),
                json!({"https://example.org/T": "urn:a"}),
                json!({"https://example.org/p": 1}),
                json!({"@none": 1}),
                json!({"@none": {"https://example.org/p": 1}}),
                json!({"x": 1}),
            ],
            body: |key, value| attribute(json!({"type": "Property"}), key, value),
        },
        Position {
            core: "json",
            iri: format!("{NGSI}hasJSON"),
            values: vec![json!({"code": "a"}), json!([1]), json!("s"), json!({"@none": {"a": 1}})],
            body: |key, value| attribute(json!({"type": "JsonProperty"}), key, value),
        },
        Position {
            core: "object",
            iri: format!("{NGSI}hasObject"),
            values: vec![
                json!("urn:x"),
                json!(["urn:x", "urn:y"]),
                json!({"fr": "urn:x"}),
                json!({"k": "urn:x"}),
                json!("Building"),
                json!({"@none": "urn:x"}),
                json!({"urn:a": {}}),
                json!({"@none": {"@id": "urn:x"}}),
                json!({"https://example.org/T": {"@id": "urn:a"}}),
                json!({"@id": "urn:x"}),
            ],
            body: |key, value| attribute(json!({"type": "Relationship"}), key, value),
        },
        Position {
            core: "objectList",
            iri: format!("{NGSI}hasObjectList"),
            values: vec![
                json!([{"object": "urn:x"}, {"object": "urn:y"}]),
                json!(["urn:x", "urn:y"]),
                json!({"@none": [{"object": "urn:x"}]}),
            ],
            body: |key, value| attribute(json!({"type": "ListRelationship"}), key, value),
        },
        Position {
            core: "object",
            iri: format!("{NGSI}hasObject"),
            values: vec![json!("urn:x"), json!({"@none": "urn:x"}), json!("Building"), json!({"urn:a": {}})],
            body: |key, value| attribute(json!({"type": "ListRelationship"}), "objectList", &json!([{key: value}])),
        },
        Position {
            core: "vocab",
            iri: format!("{NGSI}hasVocab"),
            values: vec![
                json!("Celsius"),
                json!(["Celsius", "Kelvin"]),
                json!({"@none": "Celsius"}),
                json!({"Celsius": {}}),
            ],
            body: |key, value| attribute(json!({"type": "VocabProperty"}), key, value),
        },
        Position {
            core: "languageMap",
            iri: format!("{NGSI}hasLanguageMap"),
            values: vec![json!({"fr": "bonjour", "en": "hello"}), json!({"@none": "bonjour"})],
            body: |key, value| attribute(json!({"type": "LanguageProperty"}), key, value),
        },
        Position {
            core: "valueList",
            iri: format!("{NGSI}hasValueList"),
            values: vec![json!([1, 2]), json!(["a", "b"]), json!({"@none": [1, 2]})],
            body: |key, value| attribute(json!({"type": "ListProperty"}), key, value),
        },
    ]
}

/// The value members of an instance declaring no `type`, whose family the
/// value member implies (clause 4.5.2.3 and its siblings).
fn typeless_positions() -> Vec<Position> {
    vec![
        Position {
            core: "value",
            iri: format!("{NGSI}hasValue"),
            values: vec![
                json!([1]),
                json!("bonjour"),
                json!({"type": "Point", "coordinates": [1, 2]}),
                json!({"code": "a"}),
                json!("urn:x"),
            ],
            body: |key, value| attribute(json!({}), key, value),
        },
        Position {
            core: "object",
            iri: format!("{NGSI}hasObject"),
            values: vec![json!("urn:x"), json!(["urn:x", "urn:y"]), json!("Building")],
            body: |key, value| attribute(json!({}), key, value),
        },
    ]
}

/// The value members of a sub-attribute.
fn sub_attribute_positions() -> Vec<Position> {
    vec![
        Position {
            core: "value",
            iri: format!("{NGSI}hasValue"),
            values: vec![json!([1]), json!("bonjour"), json!({"code": "a"})],
            body: |key, value| {
                attribute(
                    json!({"type": "Property", "value": 1, "sub": {"type": "Property", key: value}}),
                    "unitCode",
                    &json!("CEL"),
                )
            },
        },
        Position {
            core: "object",
            iri: format!("{NGSI}hasObject"),
            values: vec![json!("urn:x"), json!("Building")],
            body: |key, value| {
                attribute(
                    json!({"type": "Property", "value": 1, "sub": {"type": "Relationship", key: value}}),
                    "unitCode",
                    &json!("CEL"),
                )
            },
        },
    ]
}

/// The members an instance or an entity carries beside its value, and the
/// members of a geometry.
fn member_positions() -> Vec<Position> {
    let date = "2020-01-01T00:00:00Z";
    let later = "2030-01-01T00:00:00Z";
    vec![
        Position {
            core: "observedAt",
            iri: format!("{NGSI}observedAt"),
            values: vec![json!(date), json!({"@none": date}), json!({"k": date})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "datasetId",
            iri: format!("{NGSI}datasetId"),
            values: vec![json!("urn:x"), json!("x"), json!({"@none": "urn:x"}), json!({"urn:x": {}})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "unitCode",
            iri: format!("{NGSI}unitCode"),
            values: vec![json!("CEL"), json!({"@none": "CEL"})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "instanceId",
            iri: format!("{NGSI}instanceId"),
            values: vec![json!("urn:x"), json!("x"), json!({"@none": "urn:x"}), json!({"urn:x": {}})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "expiresAt",
            iri: format!("{NGSI}expiresAt"),
            values: vec![json!(later), json!({"@none": later})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "createdAt",
            iri: format!("{NGSI}createdAt"),
            values: vec![json!(date)],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "valueType",
            iri: format!("{NGSI}hasValueType"),
            values: vec![json!("Celsius"), json!({"@none": "Celsius"})],
            body: |key, value| attribute(json!({"type": "Property", "value": 1}), key, value),
        },
        Position {
            core: "objectType",
            iri: format!("{NGSI}hasObjectType"),
            values: vec![json!("Building"), json!({"@none": "Building"})],
            body: |key, value| attribute(json!({"type": "Relationship", "object": "urn:x"}), key, value),
        },
        Position {
            core: "scope",
            iri: format!("{NGSI}scope"),
            values: vec![json!("/a/b"), json!(["/a/b", "/c"]), json!({"@none": "/a/b"})],
            body: |key, value| entity(&json!({key: value})),
        },
        Position {
            core: "expiresAt",
            iri: format!("{NGSI}expiresAt"),
            values: vec![json!(later), json!({"@none": later})],
            body: |key, value| entity(&json!({key: value})),
        },
        Position {
            core: "location",
            iri: format!("{NGSI}location"),
            values: vec![
                json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}),
                json!({"@none": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}}),
            ],
            body: |key, value| entity(&json!({key: value})),
        },
        Position {
            core: "coordinates",
            iri: "https://purl.org/geojson/vocab#coordinates".to_owned(),
            values: vec![json!([1, 2]), json!({"@none": [1, 2]})],
            body: |key, value| attribute(json!({"type": "GeoProperty"}), "value", &json!({"type": "Point", key: value})),
        },
        Position {
            core: "bbox",
            iri: "https://purl.org/geojson/vocab#bbox".to_owned(),
            values: vec![json!([1, 2, 1, 2])],
            body: |key, value| {
                attribute(
                    json!({"type": "GeoProperty"}),
                    "value",
                    &json!({"type": "Point", "coordinates": [1, 2], key: value}),
                )
            },
        },
    ]
}

/// The entry points a written entity reaches expansion by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    /// Create Entity, and a batch item.
    Create,
    /// Append or Update Entity Attributes.
    Patch,
    /// Merge Entity (clause 5.5.12).
    Merge,
    /// The attribute fragment of clauses 5.6.4 and 5.6.19.
    Fragment,
    /// A Temporal Evolution a peer answered with.
    Temporal,
    /// An entity a peer notified (clause 5.8.6).
    Notified,
}

/// Every entry point.
const ENTRIES: [Entry; 6] = [Entry::Create, Entry::Patch, Entry::Merge, Entry::Fragment, Entry::Temporal, Entry::Notified];

impl Entry {
    /// The body `entity` is written as at this entry point: the entity, its
    /// members alone for a patch or a merge, its attribute `a` alone for a
    /// fragment, every attribute as its instances for a Temporal Evolution;
    /// `None` where the entry point carries no such body.
    fn body(self, entity: &Value) -> Option<Value> {
        let mut body = entity.clone();
        let members = body.as_object_mut().expect("an entity");
        match self {
            Entry::Create | Entry::Notified => {}
            Entry::Patch | Entry::Merge => {
                members.remove("id");
                members.remove("type");
            }
            Entry::Fragment => return members.remove("a"),
            Entry::Temporal => {
                for (name, member) in members.iter_mut() {
                    if !["id", "type", "scope", "expiresAt", "t"].contains(&name.as_str()) && member.is_object() {
                        *member = json!([member.take()]);
                    }
                }
            }
        }
        Some(body)
    }
}

/// What a route stores of a body.
#[derive(Debug, PartialEq)]
enum Stored {
    /// An entity, a patch, a merge or a notified entity.
    Document(EntityDocument),
    /// An attribute fragment.
    Fragment(Box<AttributeFragment>),
    /// A Temporal Evolution.
    Temporal(TemporalDocument),
}

/// Why a route refused a body.
#[derive(Debug)]
enum Refusal {
    /// The typed read refused the body, which the HTTP binding answers with
    /// `BadRequestData`.
    Read,
    /// The JSON-LD processor refused the document, which the binding answers
    /// with `BadRequestData`.
    Processor,
    /// The expanded document is no write, which the binding answers with
    /// `BadRequestData`.
    Entity(EntityRefusal),
    /// A Linked Entity a peer nested is no entity, which refuses the entity
    /// nesting it as the expanded document's refusal does.
    LinkedEntity,
    /// A failure no row expects: the context, the serialization for the
    /// processor or the value limit.
    Other,
}

impl From<ExpansionError> for Refusal {
    fn from(error: ExpansionError) -> Refusal {
        match error {
            ExpansionError::Processor(_) => Refusal::Processor,
            ExpansionError::Refused(refusal) => Refusal::Entity(refusal),
            ExpansionError::Context(_) | ExpansionError::PayloadBudget(_) | ExpansionError::CompactDocument(_) => Refusal::Other,
        }
    }
}

/// What a route makes of a body: what it stores, or its refusal.
type Outcome = Result<Stored, Refusal>;

/// One context and body of the corpus, with the same value under the core
/// term.
struct Row {
    /// The row, written for a failure.
    label: String,
    /// The body `@context` defining `t`.
    context: Value,
    /// The entity writing the value under `t`.
    body: Value,
    /// The entity writing the value under the core term.
    core_body: Value,
    /// How the stored documents are compared.
    comparison: Comparison,
}

/// Every row of the corpus.
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for (position, comparison) in positions() {
        let mut contexts: Vec<(&str, Value)> = kinds(&position.iri)
            .into_iter()
            .map(|(kind, definition)| (kind, json!({"t": definition})))
            .collect();
        contexts.push(("language-null", json!({"@language": "fr", "t": {"@id": position.iri, "@language": null}})));
        contexts.push(("direction-null", json!({"@direction": "rtl", "t": {"@id": position.iri, "@direction": null}})));
        for (kind, context) in contexts {
            for value in &position.values {
                rows.push(Row {
                    label: format!("{} {kind} {value}", position.core),
                    context: context.clone(),
                    body: (position.body)("t", value),
                    core_body: (position.body)(position.core, value),
                    comparison,
                });
            }
        }
    }
    for value in [json!([1]), json!({"x": 1}), json!("bonjour")] {
        rows.push(Row {
            label: format!("value nest-n {value}"),
            context: json!({"n": "@nest", "t": {"@id": format!("{NGSI}hasValue"), "@nest": "n"}}),
            body: entity(&json!({"a": {"type": "Property", "n": {"t": value}}})),
            core_body: entity(&json!({"a": {"type": "Property", "n": {"value": value}}})),
            comparison: Comparison::Whole,
        });
    }
    rows
}

/// The body `@context` `context`.
fn spec(context: &Value) -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"))
}

/// The processor's reading of `body`, written at `entry`, as written under
/// `context`.
async fn processor(engine: &JsonLdEngine, entry: Entry, context: &Value, body: &Value) -> Outcome {
    let processed = engine.expansion_context(&spec(context)).await.expect("the context processes");
    let name: AttributeName = "a".parse().expect("an attribute name");
    let text = match entry {
        Entry::Fragment => json!({"a": body}).to_string(),
        Entry::Create | Entry::Patch | Entry::Merge | Entry::Temporal | Entry::Notified => body.to_string(),
    };
    let expanded = processed.expand_text(engine, text.as_bytes()).await.map_err(|_| Refusal::Processor)?;
    match entry {
        Entry::Create | Entry::Patch | Entry::Merge | Entry::Notified => decode_entity(expanded).map(Stored::Document),
        Entry::Fragment => decode_attribute_fragment(&name, expanded).map(|fragment| Stored::Fragment(Box::new(fragment))),
        Entry::Temporal => decode_temporal(expanded, EntitySystemTimes::default()).map(Stored::Temporal),
    }
    .map_err(Refusal::Entity)
}

/// The broker's reading of `body`, written at `entry` under `context`: read as
/// the entry point reads it, then expanded as it expands it.
async fn broker(engine: &JsonLdEngine, entry: Entry, context: &Value, body: &Value) -> Outcome {
    let expansion = EntityExpansion::prepare(engine, &spec(context)).await.expect("the context processes");
    let text = body.to_string();
    let reading = expansion.context().terms().reading();
    match entry {
        Entry::Create => {
            let entity = Entity::<AttributeValue>::from_request_text(text.as_bytes(), reading).map_err(|_| Refusal::Read)?;
            Ok(Stored::Document(expansion.entity(&entity, Normalization::Entity).await?))
        }
        Entry::Patch => {
            let patch = EntityPatch::<AttributeValue>::from_request_text(text.as_bytes(), reading).map_err(|_| Refusal::Read)?;
            Ok(Stored::Document(expansion.entity_patch(&patch, Normalization::Entity).await?))
        }
        Entry::Merge => {
            let patch = EntityPatch::<MergeMember>::from_request_text(text.as_bytes(), reading).map_err(|_| Refusal::Read)?;
            Ok(Stored::Document(expansion.entity_patch(&patch, Normalization::MemberDeletions).await?))
        }
        Entry::Fragment => {
            let name: AttributeName = "a".parse().expect("an attribute name");
            let written = WrittenAttribute::from_request_text(text.as_bytes(), reading).map_err(|_| Refusal::Read)?;
            let member: MergeMember = written.read(&name, reading).map_err(|_| Refusal::Read)?;
            Ok(Stored::Fragment(Box::new(expansion.attribute(&name, &member).await?)))
        }
        Entry::Temporal => {
            let raw = RawValue::from_string(text).expect("the body is JSON");
            let temporal = TemporalEntity::from_node(expansion.context().reading().read(JsonPiece::new(&raw))).map_err(|_| Refusal::Read)?;
            Ok(Stored::Temporal(expansion.temporal(temporal).await?))
        }
        Entry::Notified => {
            let raw = RawValue::from_string(text).expect("the body is JSON");
            let entity = Entity::from_node(expansion.context().reading().read(JsonPiece::new(&raw))).map_err(|_| Refusal::Read)?;
            let notified = expansion.notified(entity).await.map_err(|refusal| match refusal {
                ReceivedRefusal::Expansion(error) => Refusal::from(error),
                ReceivedRefusal::Refused(refusal) => Refusal::Entity(refusal),
                ReceivedRefusal::NoLinkedEntityNode { .. } | ReceivedRefusal::LinkedEntityUnread(_) => Refusal::LinkedEntity,
            })?;
            Ok(Stored::Document(notified.document))
        }
    }
}

/// Whether two outcomes agree, compared as `comparison` says: the same
/// document, or both refused with `BadRequestData`, a refusal of the expanded
/// document by the same rule on both routes.
fn agree(broker: &Outcome, processor: &Outcome, comparison: Comparison) -> bool {
    match (broker, processor) {
        (Ok(broker), Ok(processor)) => match comparison {
            Comparison::Whole => broker == processor,
            Comparison::FamilyImplied => family_free(broker) == family_free(processor),
        },
        (Err(Refusal::Other), _) | (_, Err(Refusal::Other)) | (Ok(_), Err(_)) | (Err(_), Ok(_)) => false,
        (Err(Refusal::Entity(broker)), Err(Refusal::Entity(processor))) => mem::discriminant(broker) == mem::discriminant(processor),
        (
            Err(Refusal::Read | Refusal::Processor | Refusal::Entity(_) | Refusal::LinkedEntity),
            Err(Refusal::Read | Refusal::Processor | Refusal::Entity(_) | Refusal::LinkedEntity),
        ) => true,
    }
}

/// What `stored` holds, written as JSON without the `@type` of any attribute
/// instance.
fn family_free(stored: &Stored) -> Option<Value> {
    let Stored::Document(document) = stored else {
        return None;
    };
    let mut written = serde_json::to_value(document).expect("the document writes");
    for node in written.as_array_mut().into_iter().flatten() {
        drop_instance_types(node);
    }
    Some(written)
}

/// Remove the `@type` of every attribute instance under `node`, at every depth
/// of sub-attributes.
fn drop_instance_types(node: &mut Value) {
    for (name, member) in node.as_object_mut().into_iter().flatten() {
        if name.starts_with('@') {
            continue;
        }
        for instance in member.as_array_mut().into_iter().flatten() {
            if let Some(members) = instance.as_object_mut() {
                members.remove("@type");
                drop_instance_types(instance);
            }
        }
    }
}

/// The rows of `entry` whose broker reading differs from the processor's:
/// those whose core reading agrees, and the labels of those whose core
/// reading differs alike.
async fn differences(engine: &JsonLdEngine, entry: Entry, rows: &[Row]) -> (Vec<String>, Vec<String>, usize) {
    let mut alias_differences = Vec::new();
    let mut core_differences = Vec::new();
    let mut compared = 0_usize;
    for row in rows {
        let (Some(body), Some(core_body)) = (entry.body(&row.body), entry.body(&row.core_body)) else {
            continue;
        };
        if row.comparison == Comparison::FamilyImplied && matches!(entry, Entry::Fragment | Entry::Temporal) {
            continue;
        }
        compared += 1;
        let broker = broker(engine, entry, &row.context, &body).await;
        let processor = processor(engine, entry, &row.context, &body).await;
        if agree(&broker, &processor, row.comparison) {
            continue;
        }
        let core_broker = self::broker(engine, entry, &json!({}), &core_body).await;
        let core_processor = self::processor(engine, entry, &json!({}), &core_body).await;
        if agree(&core_broker, &core_processor, row.comparison) {
            alias_differences.push(format!("{entry:?} {}\n  broker {broker:?}\n  processor {processor:?}", row.label));
        } else {
            core_differences.push(row.label.clone());
        }
    }
    (alias_differences, core_differences, compared)
}

#[tokio::test]
async fn every_member_under_a_user_term_for_a_core_term_is_stored_as_the_processor_reads_the_body_as_written() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let rows = rows();
    pretty_assertions::assert_eq!(rows.len(), 2027);
    let (alias_differences, core_differences, _) = differences(&engine, Entry::Create, &rows).await;
    assert!(alias_differences.is_empty(), "{}", alias_differences.join("\n"));
    // The differences of the core reading itself, each under a term that
    // expands as the core term does: a `createdAt` a producer writes is
    // ignored (clause 5.2.2) where JSON-LD keeps it; an `object` written as a
    // node reference and a `valueList` written as an object are refused,
    // Table 5.2.6-1 making `object` a string and Table 5.2.36-1 `valueList` an
    // array; a concise `objectList` of bare targets reads as the targets
    // (clause 4.5.22.3), which JSON-LD reads as strings; and an attribute
    // written as an object holding `@none` alone reads as a concise Property.
    let faithful_location = ["plain", "none", "set", "nest"]
        .map(|kind| format!(r#"location {kind} {{"@none":{{"type":"GeoProperty","value":{{"coordinates":[1,2],"type":"Point"}}}}}}"#));
    let created_at = core_differences.iter().filter(|label| label.starts_with("createdAt ")).count();
    let others: Vec<&str> = core_differences
        .iter()
        .map(String::as_str)
        .filter(|label| !label.starts_with("createdAt "))
        .collect();
    pretty_assertions::assert_eq!(created_at, 23);
    pretty_assertions::assert_eq!(
        others,
        [
            r#"object id {"@id":"urn:x"}"#,
            r#"objectList c-list ["urn:x","urn:y"]"#,
            r#"valueList c-list {"@none":[1,2]}"#
        ]
        .into_iter()
        .chain(faithful_location.iter().map(String::as_str))
        .collect::<Vec<_>>()
    );
}

/// Every other entry point reads a member under a user term for a core term
/// as the processor reads the body as written, with no difference of the core
/// reading beyond the ones Create has, but one: a Temporal Evolution a peer
/// answered with is read with no entity `scope`, which its typed reading
/// drops and JSON-LD expansion of the body as written reads as an attribute
/// the assembly refuses, under the core term as under every term that expands
/// as it does.
#[tokio::test]
async fn every_entry_point_stores_a_member_under_a_user_term_as_the_processor_reads_it() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let rows = rows();
    let (_, create_core_differences, _) = differences(&engine, Entry::Create, &rows).await;
    let temporal_scope: Vec<String> = ["plain", "none", "set", "nest"]
        .into_iter()
        .flat_map(|kind| [json!("/a/b"), json!(["/a/b", "/c"]), json!({"@none": "/a/b"})].map(|value| format!("scope {kind} {value}")))
        .collect();
    for entry in ENTRIES.into_iter().filter(|entry| *entry != Entry::Create) {
        let (alias_differences, core_differences, compared) = differences(&engine, entry, &rows).await;
        assert!(compared > 0, "{entry:?}");
        assert!(alias_differences.is_empty(), "{}", alias_differences.join("\n"));
        let new: Vec<&String> = core_differences.iter().filter(|label| !create_core_differences.contains(label)).collect();
        let expected: Vec<&String> = match entry {
            Entry::Temporal => temporal_scope.iter().collect(),
            Entry::Create | Entry::Patch | Entry::Merge | Entry::Fragment | Entry::Notified => Vec::new(),
        };
        pretty_assertions::assert_eq!(new, expected, "{entry:?}");
    }
}
