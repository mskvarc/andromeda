//! Counting what a written document costs against the payload budget.
//!
//! ETSI GS CIM 009 v1.9.1 sets no size for an entity or a geometry; clause
//! 6.3.2 answers a request whose input "was too large" with 413
//! `RequestEntityTooLarge`. The budget bounds what one write makes the broker
//! hold, and it is counted on the written document the expansion produced: the
//! typed expansion does not multiply a payload as a JSON-LD node tree would, so
//! the count is the same before and after it. Two things are counted:
//!
//! - the positions of every `GeoProperty` geometry (clause 4.7), written as an
//!   object or as the JSON string encoding it (clause 4.7.2), each geometry
//!   against the position limit;
//! - every other value the document holds, against the entity's value limit.
//!   A JSON literal (clause 4.5.24) counts once whatever it holds, as it is
//!   kept verbatim.

use andromeda_ngsi_ld_entity::{
    document::{
        EntityDocument,
        attribute_member::AttributeMember,
        instance_document::InstanceDocument,
        slot::Slot,
        written_value::{ValueSlot, WrittenValue},
    },
    expanded_value::ExpandedValue,
    geometry_value::GeometryValue,
    value_mode::{Fragment, FragmentMember},
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_number::json_value::value_census::ValueTally;
use andromeda_ngsi_ld_representation::payload_budget::{EntityPayloadBudget, GeometryOwner, PayloadBudgetExceeded};
use indexmap::IndexMap;

/// Admit a written entity document whose census stays within `budget`.
///
/// # Errors
///
/// Returns the first [`PayloadBudgetExceeded`] the census meets: a geometry
/// over the position limit, or the value count passing the entity limit.
pub fn admit_entity_document(budget: EntityPayloadBudget, document: &EntityDocument) -> Result<(), PayloadBudgetExceeded> {
    let census = DocumentCensus::new(budget);
    census.count(1 + usize::from(document.id().is_some()) + document.types().len())?;
    if let Some(scope) = document.scope() {
        census.count(match scope {
            Slot::Set(scopes) => scopes.as_slice().len(),
            Slot::Remove => 1,
        })?;
    }
    census.count(usize::from(document.expires_at().is_some()))?;
    census.members(document.attributes())
}

/// Admit the written instance clauses 5.6.4 and 5.6.19 write to `attribute`,
/// whose census stays within `budget`.
///
/// # Errors
///
/// Returns the first [`PayloadBudgetExceeded`] the census meets, on the same
/// terms as [`admit_entity_document`].
pub fn admit_instance_document(budget: EntityPayloadBudget, attribute: &AttributeName, instance: &InstanceDocument) -> Result<(), PayloadBudgetExceeded> {
    DocumentCensus::new(budget).instance(attribute, instance)
}

/// The running count of one document's census.
struct DocumentCensus {
    /// The limits the document is counted against.
    budget: EntityPayloadBudget,
    /// The values counted so far outside geometry positions.
    values: ValueTally,
}

impl DocumentCensus {
    /// A census of nothing yet, under `budget`.
    const fn new(budget: EntityPayloadBudget) -> DocumentCensus {
        DocumentCensus {
            budget,
            values: ValueTally::new(budget.json_values),
        }
    }

    /// Count `values` values, refusing once the count passes the entity limit.
    fn count(&self, values: usize) -> Result<(), PayloadBudgetExceeded> {
        (0..values).try_for_each(|_| {
            self.values.admit_one().map_err(|_exceeded| PayloadBudgetExceeded::EntityJsonValues {
                limit: self.budget.json_values,
            })
        })
    }

    /// Count every attribute member of an entity or an instance.
    fn members(&self, members: &IndexMap<AttributeName, AttributeMember>) -> Result<(), PayloadBudgetExceeded> {
        members.iter().try_for_each(|(name, member)| match member {
            AttributeMember::Remove => self.count(1),
            AttributeMember::Instances(instances) => {
                self.count(1)?;
                instances.iter().try_for_each(|instance| self.instance(name, instance))
            }
        })
    }

    /// Count one written instance of `attribute`.
    fn instance(&self, attribute: &AttributeName, instance: &InstanceDocument) -> Result<(), PayloadBudgetExceeded> {
        let members = [
            instance.family().is_some(),
            instance.dataset_id().is_some(),
            instance.observed_at().is_some(),
            instance.expires_at().is_some(),
            instance.unit_code().is_some(),
            instance.value_type().is_some(),
            instance.deleted_at().is_some(),
            instance.instance_id().is_some(),
        ];
        let object_types = instance.object_types().map_or(0, |slot| match slot {
            Slot::Set(types) => types.len(),
            Slot::Remove => 1,
        });
        self.count(1 + members.into_iter().filter(|held| *held).count() + object_types)?;
        match instance.value() {
            ValueSlot::Absent => Ok(()),
            ValueSlot::Remove(_) => self.count(1),
            ValueSlot::Set(value) => self.written_value(attribute, value),
        }?;
        self.members(instance.sub_attributes())
    }

    /// Count the value one instance writes.
    fn written_value(&self, attribute: &AttributeName, value: &WrittenValue) -> Result<(), PayloadBudgetExceeded> {
        match value {
            WrittenValue::Value(values) => values.iter().try_for_each(|value| self.expanded_value(value)),
            WrittenValue::ValueList(items) => {
                self.count(1)?;
                items.iter().try_for_each(|item| self.expanded_value(item))
            }
            WrittenValue::Geometry(geometry) => self.geometry(attribute, geometry),
            WrittenValue::Object(objects) => self.count(objects.len()),
            WrittenValue::LanguageMap(entries) => self.count(1 + entries.entries().len()),
            WrittenValue::Vocab(vocab) => self.count(vocab.len()),
            WrittenValue::Json(literals) => self.count(literals.len()),
            WrittenValue::ObjectList(objects) => self.count(1 + objects.len()),
        }
    }

    /// Count one geometry: its positions against the position limit, the
    /// geometry itself as one value.
    fn geometry(&self, attribute: &AttributeName, geometry: &GeometryValue) -> Result<(), PayloadBudgetExceeded> {
        if !self.budget.geometry_positions.admits(geometry.form().position_count()) {
            return Err(PayloadBudgetExceeded::GeometryPositions {
                owner: GeometryOwner::Attribute(attribute.clone()), // clone: the refusal names the attribute it refuses
                limit: self.budget.geometry_positions,
            });
        }
        self.count(1)
    }

    /// Count one value of a Property or a list, and every value below it.
    fn expanded_value(&self, value: &ExpandedValue<Fragment>) -> Result<(), PayloadBudgetExceeded> {
        self.count(1)?;
        match value {
            ExpandedValue::Literal(_) | ExpandedValue::Json(_) => Ok(()),
            ExpandedValue::List(items) => items.iter().try_for_each(|item| self.expanded_value(item)),
            ExpandedValue::Node(node) => node.members().values().try_for_each(|member| match member {
                FragmentMember::Values(values) => values.iter().try_for_each(|value| self.expanded_value(value)),
                FragmentMember::Remove => self.count(1),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_geometry_admission::admit_compact_geometries,
        document_census::{admit_entity_document, admit_instance_document},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_entity::document::{EntityDocument, instance_document::InstanceDocument};
    use andromeda_ngsi_ld_expansion::{entity_expansion::EntityExpansion, normalization::Normalization};
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_model::{
        attribute::instance::{Attribute, AttributeValue},
        bounded_read_failure::BoundedReadFailure,
        entity::Entity,
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
    };
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_representation::{
        attribute_nesting::AttributeNestingLimit,
        payload_budget::{EntityPayloadBudget, GeometryOwner, PayloadBudgetExceeded},
    };
    use sonic_rs::{Value, json};
    use std::{num::NonZeroUsize, slice::from_ref};

    fn budget(values: usize, positions: usize) -> EntityPayloadBudget {
        EntityPayloadBudget {
            json_values: JsonValueLimit::new(NonZeroUsize::new(values).expect("a positive value limit")),
            geometry_positions: GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive position limit")),
            attribute_nesting: AttributeNestingLimit::DECODABLE_CEILING,
        }
    }

    fn document(expanded: &Value) -> EntityDocument {
        EntityDocument::from_slice(&sonic_rs::to_vec(expanded).expect("JSON")).expect("a written document")
    }

    /// A Vehicle located by a square: one ring of five positions.
    fn located() -> EntityDocument {
        document(&json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.org/Vehicle"],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Polygon"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@list": [
                        {"@list": [{"@value": 0}, {"@value": 0}]},
                        {"@list": [{"@value": 1}, {"@value": 0}]},
                        {"@list": [{"@value": 1}, {"@value": 1}]},
                        {"@list": [{"@value": 0}, {"@value": 1}]},
                        {"@list": [{"@value": 0}, {"@value": 0}]}
                    ]}]}]
                }]
            }]
        }]))
    }

    /// Clause 6.3.2: a geometry over the position limit is refused, naming
    /// its attribute; one at the limit is admitted.
    #[test]
    fn a_geometry_is_counted_against_the_position_limit() {
        let refusal = admit_entity_document(budget(1_000, 4), &located()).expect_err("five positions exceed four");
        let PayloadBudgetExceeded::GeometryPositions {
            owner: GeometryOwner::Attribute(owner),
            ..
        } = refusal
        else {
            panic!("the refusal names the geometry: {refusal:?}");
        };
        pretty_assertions::assert_eq!(owner.as_str(), "https://uri.etsi.org/ngsi-ld/location");
        admit_entity_document(budget(1_000, 5), &located()).expect("five positions are within five");
    }

    /// Every item of a Property value counts against the entity limit, so a
    /// value list longer than the limit is refused.
    #[test]
    fn every_value_of_a_property_counts_against_the_entity_limit() {
        let items: Vec<Value> = (0..20).map(|item| json!({"@value": item})).collect();
        let numbers = document(&json!([{
            "@id": "urn:ngsi-ld:Probe:1",
            "@type": ["https://example.org/Probe"],
            "https://example.org/n": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": items}]
        }]));
        assert!(matches!(
            admit_entity_document(budget(10, 10), &numbers),
            Err(PayloadBudgetExceeded::EntityJsonValues { .. })
        ));
        admit_entity_document(budget(100, 10), &numbers).expect("the values fit the limit");
    }

    #[test]
    fn an_attribute_fragment_is_counted_like_an_entity_attribute() {
        let attribute: AttributeName = "https://example.org/n".parse().expect("a valid attribute name");
        let fragment = InstanceDocument::from_slice(
            &attribute,
            &sonic_rs::to_vec(&json!({
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}, {"@value": 2}, {"@value": 3}]
            }))
            .expect("JSON"),
        )
        .expect("a written instance");
        assert!(admit_instance_document(budget(3, 10), &attribute, &fragment).is_err());
        admit_instance_document(budget(10, 10), &attribute, &fragment).expect("the values fit the limit");
    }

    /// A geometry written under a term that redefines `hasValue` is held as
    /// written, so the compact admission does not count it; the JSON-LD
    /// processor expands it, and the expanded document is counted against the
    /// position limit as any other (clause 6.3.2).
    #[tokio::test]
    async fn a_geometry_held_as_written_is_counted_once_the_processor_expanded_it() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
        let context = json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@context": {"x": "https://example.org/x"}}});
        let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
        let expansion = EntityExpansion::prepare(&engine, &spec).await.expect("the context processes");
        let body = json!({
            "id": "urn:ngsi-ld:Area:1",
            "type": "Area",
            "zone": {"type": "GeoProperty", "t": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]}}
        })
        .to_string();
        let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), expansion.context().terms().reading()).expect("the body reads");
        let four = GeometryPositionLimit::new(NonZeroUsize::new(4).expect("a positive limit"));
        admit_compact_geometries(four, entity.attribute_members()).expect("a held geometry is not counted before expansion");
        let document = expansion
            .entity(&entity, Normalization::Entity)
            .await
            .expect("the processor expands the entity");
        let refusal = admit_entity_document(budget(1_000, 4), &document).expect_err("five positions exceed four");
        assert!(
            matches!(&refusal, PayloadBudgetExceeded::GeometryPositions { owner: GeometryOwner::Attribute(name), .. } if name.as_str().ends_with("/zone")),
            "{refusal:?}"
        );
    }

    /// The attributes, instances and sub-attributes `members` hold, every
    /// level below included.
    fn elements<'m>(members: impl Iterator<Item = &'m AttributeValue>) -> usize {
        members
            .map(|member| {
                let instances: &[Attribute] = match member {
                    AttributeValue::NgsiLdNull => &[],
                    AttributeValue::Single(instance) => from_ref(instance.as_ref()),
                    AttributeValue::Multiple(instances) => instances,
                };
                1 + instances
                    .iter()
                    .map(|instance| 1 + elements(instance.common().sub_attributes.values()))
                    .sum::<usize>()
            })
            .sum()
    }

    /// An entity whose members are `count` members each written by `member`.
    fn written(count: usize, member: impl Fn(usize) -> Value) -> String {
        let mut entity = json!({"id": "urn:ngsi-ld:Probe:1", "type": "Probe"});
        for index in 0..count {
            entity[format!("a{index}").as_str()] = member(index);
        }
        entity.to_string()
    }

    /// Clause 6.3.2: the reading charges each attribute, instance and
    /// sub-attribute no more values than the census of the expanded document
    /// makes of it, so a body the reading refuses as over the entity value
    /// limit is one the census of the whole entity refuses, under every limit,
    /// and a body it admits is read whole. The shapes include values the
    /// census counts as nothing (an empty array, an empty JSON literal), so
    /// only the member, the instance and the family the expansion writes carry
    /// the charge there, and an attribute written three times, of which the
    /// entity holds the last.
    #[tokio::test]
    async fn a_body_the_reading_refuses_is_one_the_census_refuses() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
        let expansion = EntityExpansion::prepare(&engine, &ContextSpec::core_only())
            .await
            .expect("the core context processes");
        let reading = expansion.context().terms().reading();
        let property = |value: Value| json!({"type": "Property", "value": value});
        let shapes = [
            ("concise", written(12, |index| json!(index))),
            ("normalized", written(12, |index| property(json!(index)))),
            ("empty value", written(12, |_| json!([]))),
            ("empty JSON", written(12, |_| json!({"type": "JsonProperty", "json": []}))),
            ("geometry", written(12, |_| json!({"type": "Point", "coordinates": [0, 0]}))),
            (
                "relationship",
                written(12, |_| json!({"type": "Relationship", "object": "urn:ngsi-ld:Probe:2"})),
            ),
            ("instances", written(1, |_| Value::from(vec![property(json!(1)); 24]))),
            (
                "datasets",
                written(1, |_| {
                    Value::from(
                        (0..24)
                            .map(|index| json!({"type": "Property", "value": index, "datasetId": format!("urn:ngsi-ld:Dataset:{index}")}))
                            .collect::<Vec<_>>(),
                    )
                }),
            ),
            (
                "sub-attributes",
                written(1, |_| {
                    let mut instance = property(json!(0));
                    for index in 0..12 {
                        instance[format!("s{index}").as_str()] = json!(index);
                    }
                    instance
                }),
            ),
            (
                "listed sub-attributes",
                written(2, |_| {
                    let mut instance = property(json!(0));
                    instance["s"] = Value::from(vec![property(json!(1)); 8]);
                    instance
                }),
            ),
            (
                "repeated",
                format!(
                    r#"{{"id":"urn:ngsi-ld:Probe:1","type":"Probe",{repeated},"z":1}}"#,
                    repeated = vec![format!(r#""a":{}"#, Value::from(vec![property(json!(1)); 12])); 3].join(",")
                ),
            ),
        ];
        for (shape, body) in shapes {
            let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), reading).expect("the body reads");
            let whole = elements(entity.attrs.values());
            let document = expansion.entity(&entity, Normalization::Entity).await.expect("the entity expands");
            let (mut refused, mut admitted) = (0, 0);
            for limit in 1..=200 {
                let bounds = DecodeBounds::new(
                    GeometryPositionLimit::new(NonZeroUsize::new(1_000).expect("a positive limit")),
                    JsonValueLimit::new(NonZeroUsize::new(limit).expect("a positive limit")),
                );
                match read_within_bounds::<Entity<AttributeValue>>(body.as_bytes(), reading, bounds) {
                    Ok(read) => {
                        admitted += 1;
                        pretty_assertions::assert_eq!(
                            elements(read.attrs.values()),
                            whole,
                            "{shape}: the reading admitted a cut body under {limit} values"
                        );
                    }
                    Err(BoundedReadFailure::OverBudget(_)) => {
                        refused += 1;
                        assert!(
                            admit_entity_document(budget(limit, 1_000), &document).is_err(),
                            "{shape}: the reading refused the body under {limit} values, and the census admits it"
                        );
                    }
                    Err(BoundedReadFailure::Unreadable(error)) => panic!("{shape}: {error}"),
                }
            }
            assert!(refused > 0 && admitted > 0, "{shape}: the limits tried both refuse and admit the body");
        }
    }
}
