//! Every write operation stores a geometry written as a JSON string as the object it encodes.

use andromeda_test_suite::{
    body_json::json_absent,
    broker::{self, BrokerClient},
    geometry_strings::{Written, create_with_geometry, expect_geometry_in_entity, gate},
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, read},
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        UncheckedRequest,
        operation::{
            AppendAttributes,
            BatchCreate,
            BatchMerge,
            BatchUpdate,
            BatchUpsert,
            MergeEntity,
            MergeSimplifiedEntity,
            PartialAttributeUpdate,
            ReplaceAttribute,
            ReplaceEntity,
            UpdateAttributes,
        },
    },
    model::{Attribute, AttributeMembers, AttributeName, Change, Entity, EntityFragment, Input, Lossless, Property, RawJson, SimplifiedFragment},
};
use sonic_rs::{Value, json};
use std::slice;

/// The instant every written instance is observed at, so the concise representation keeps its `value` (clause
/// 4.5.2.3).
const OBSERVED: &str = "2022-08-09T18:25:02Z";

/// A write operation that writes a `GeoProperty` value, as the test drives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteOperation {
    /// Update Attributes.
    Update,
    /// Append Attributes.
    Append,
    /// Partial Attribute update, the fragment naming `GeoProperty`.
    Partial,
    /// Partial Attribute update, the fragment naming no `type`.
    PartialNamingNoType,
    /// Replace Entity.
    ReplaceWhole,
    /// Replace Attribute.
    ReplaceOne,
    /// Merge Entity, the fragment naming `GeoProperty`.
    Merge,
    /// Merge Entity, the fragment naming no `type`.
    MergeNamingNoType,
    /// Merge Entity with `format=simplified`.
    MergeSimplified,
    /// Batch Entity Creation.
    BatchCreation,
    /// Batch Entity Creation or Update (Upsert).
    BatchUpsert,
    /// Batch Entity Update.
    BatchUpdating,
    /// Batch Entity Merge.
    BatchMerging,
}

/// Every write operation the test drives.
const WRITES: [WriteOperation; 13] = [
    WriteOperation::Update,
    WriteOperation::Append,
    WriteOperation::Partial,
    WriteOperation::PartialNamingNoType,
    WriteOperation::ReplaceWhole,
    WriteOperation::ReplaceOne,
    WriteOperation::Merge,
    WriteOperation::MergeNamingNoType,
    WriteOperation::MergeSimplified,
    WriteOperation::BatchCreation,
    WriteOperation::BatchUpsert,
    WriteOperation::BatchUpdating,
    WriteOperation::BatchMerging,
];

impl WriteOperation {
    /// Whether the operation creates the Entity it writes, which then must not exist before it.
    fn creates(self) -> bool {
        self == WriteOperation::BatchCreation
    }

    /// The status the operation answers when it applies.
    fn applied(self) -> StatusCode {
        if self.creates() { StatusCode::CREATED } else { StatusCode::NO_CONTENT }
    }

    /// The request that writes `value` as the value of the `GeoProperty` `footprint` of `probe` through `writer`.
    fn request(self, writer: &BrokerClient, probe: &Probe, footprint: &str, value: &Value) -> Result<UncheckedRequest> {
        let entity: Entity<Input> = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
        let name = footprint.parse::<AttributeName>()?;
        let raw = |member: Value| member.to_string().parse::<RawJson>();
        let typed = raw(json!({"type": "GeoProperty", "value": value, "observedAt": OBSERVED}))?;
        let untyped = raw(json!({"value": value, "observedAt": OBSERVED}))?;
        let fragment_of = |member: &RawJson| UncheckedDocument::empty().set_member(footprint, member);
        let attribute_of = |with_type: bool| -> Result<UncheckedDocument> {
            let document = UncheckedDocument::empty()
                .set_member("value", &raw(value.clone())?)
                .set_text("observedAt", OBSERVED);
            Ok(if with_type { document.set_text("type", "GeoProperty") } else { document })
        };
        let whole = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(footprint, &typed);
        let empty = EntityFragment::builder().build()?;
        let change = Change::from(AttributeMembers::builder().property("placeholder", 1).build()?);
        let batch_fragment = EntityFragment::for_entity(probe.id.clone(), probe.entity_type.clone()).build()?;
        let id = &probe.id;
        Ok(match self {
            WriteOperation::Update => writer
                .unchecked(&UpdateAttributes::builder().id(id).fragment(&empty).build())?
                .document(&fragment_of(&typed)),
            WriteOperation::Append => writer
                .unchecked(&AppendAttributes::builder().id(id).fragment(&empty).build())?
                .document(&fragment_of(&typed)),
            WriteOperation::Partial => writer
                .unchecked(&PartialAttributeUpdate::builder().id(id).name(&name).attribute(&change).build())?
                .document(&attribute_of(true)?),
            WriteOperation::PartialNamingNoType => writer
                .unchecked(&PartialAttributeUpdate::builder().id(id).name(&name).attribute(&change).build())?
                .document(&attribute_of(false)?),
            WriteOperation::ReplaceWhole => writer.unchecked(&ReplaceEntity::builder().entity(&entity).build())?.document(&whole),
            WriteOperation::ReplaceOne => writer
                .unchecked(
                    &ReplaceAttribute::builder()
                        .id(id)
                        .name(&name)
                        .attribute(&Attribute::from(Property::builder(2).build()?))
                        .build(),
                )?
                .document(&attribute_of(true)?),
            WriteOperation::Merge => writer
                .unchecked(&MergeEntity::builder().id(id).fragment(&empty).build())?
                .document(&fragment_of(&typed)),
            WriteOperation::MergeNamingNoType => writer
                .unchecked(&MergeEntity::builder().id(id).fragment(&empty).build())?
                .document(&fragment_of(&untyped)),
            WriteOperation::MergeSimplified => writer
                .unchecked(
                    &MergeSimplifiedEntity::builder()
                        .id(id)
                        .fragment(&SimplifiedFragment::builder().value("placeholder", 1).build()?)
                        .build(),
                )?
                .document(&UncheckedDocument::empty().set_member(footprint, &raw(value.clone())?)),
            WriteOperation::BatchCreation => writer
                .unchecked(&BatchCreate::builder().entities(slice::from_ref(&entity)).build())?
                .documents(&[whole]),
            WriteOperation::BatchUpsert => writer
                .unchecked(&BatchUpsert::builder().entities(slice::from_ref(&entity)).build())?
                .documents(&[whole]),
            WriteOperation::BatchUpdating => writer
                .unchecked(&BatchUpdate::builder().fragments(slice::from_ref(&batch_fragment)).build())?
                .documents(&[whole]),
            WriteOperation::BatchMerging => writer
                .unchecked(&BatchMerge::builder().fragments(slice::from_ref(&batch_fragment)).build())?
                .documents(&[whole]),
        })
    }
}

/// Pins: each of Update Attributes, Append Attributes, Partial Attribute update with and without `type`, Replace
/// Entity, Replace Attribute, Merge Entity with and without `type`, Merge Entity with `format=simplified`, Batch Entity
/// Creation, Batch Entity Creation or Update, Batch Entity Update and Batch Entity Merge, writing a Polygon with a
/// `bbox`, foreign members and an `id` as its clause 4.7.2 string onto a `GeoProperty` the Entity holds as a Point
/// object (or creating it), applies, and Retrieve Entity and Query Entities by GET and by POST in the normalized,
/// concise, simplified and `GeoJSON` representations answer the Polygon object, in the `GeoJSON` one as the Feature's
/// `geometry` and among its `properties`; a Point object written back over the string through Update Attributes,
/// Merge Entity and Replace Attribute answers the Point object in the same reads; and Merge Entity writing the NGSI-LD
/// Null removes the geometry written as a string
/// Clause: 4.7.2, 4.5.16, 4.5.17, 5.5.8, 5.5.12, 5.6.2, 5.6.3, 5.6.4, 5.6.17, 5.6.18, 5.6.19, 5.6.7, 5.6.8, 5.6.9,
/// 5.6.10, 6.5.3.4, 6.23.3.1
#[gtest]
#[tokio::test]
async fn n_ent_mrg_9035_every_write_operation_stores_a_geometry_written_as_a_json_string_as_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let footprint = namespace.suffixed("footprint");
    let polygon = gate(&namespace)?;
    let text = json!(polygon.to_string());
    let point = json!({"type": "Point", "coordinates": [1.5, 2.5]});
    for (index, write) in WRITES.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        if !write.creates() {
            create_with_geometry(&broker, &probe, &footprint, &point, Written::Object).await?;
        }
        let answer = broker.send_unchecked(write.request(&broker, &probe, &footprint, &text)?).await;
        expect_that!(&answer, answered(write.applied()), "{write:?}");
        expect_geometry_in_entity(&broker, &probe, &footprint, &polygon, &format!("{write:?}")).await?;
    }
    for (index, write) in [WriteOperation::Update, WriteOperation::Merge, WriteOperation::ReplaceOne]
        .into_iter()
        .enumerate()
    {
        let probe = Probe::numbered(&namespace, WRITES.len() + index)?;
        create_with_geometry(&broker, &probe, &footprint, &polygon, Written::Text).await?;
        let answer = broker.send_unchecked(write.request(&broker, &probe, &footprint, &point)?).await;
        expect_that!(&answer, answered(write.applied()), "{write:?} of the object");
        expect_geometry_in_entity(&broker, &probe, &footprint, &point, &format!("{write:?} of the object")).await?;
    }
    let removed = Probe::numbered(&namespace, WRITES.len() + 3)?;
    create_with_geometry(&broker, &removed, &footprint, &polygon, Written::Text).await?;
    let null = json!("urn:ngsi-ld:null");
    let answer = broker
        .send_unchecked(WriteOperation::Merge.request(&broker, &removed, &footprint, &null)?)
        .await;
    expect_that!(&answer, answered(StatusCode::NO_CONTENT), "Merge Entity of the NGSI-LD Null");
    let body = read(
        &broker,
        &removed,
        Reading {
            call: Call::Retrieve,
            form: Form::Normalized,
        },
    )
    .await?;
    expect_that!(body, json_absent(&format!("$.{footprint}")));
    Ok(())
}
