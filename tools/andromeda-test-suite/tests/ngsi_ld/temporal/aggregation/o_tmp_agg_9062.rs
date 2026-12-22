//! A query reaching an entity of mixed attribute types or value shapes is refused as its retrieval is.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted, refused_aggregate::expect_refused, shared_averages::AskedAverage};
use cefact_units::UnitCode;
use googletest::prelude::*;
use ngsi_ld::model::{
    Input,
    Property,
    Relationship,
    evolution::{AggregationMethod, TemporalEntity},
};

/// Pins: a load recorded within one hour as a Property and then as a Relationship, as a Number and then as a String, or
/// with a `unitCode` and then without one has Retrieve and Query, by GET and by POST, as `aggregatedValues` max answer 400
/// `BadRequestData` naming load and the two values that disagree
/// Clause: 5.7.4.4, 5.7.3.4, 4.5.19, 4.5.19.1, 5.5.4
/// Recorded: clause 4.5.19 gives a period one value per Attribute and says nothing about instances of one period that
/// differ in type, in datatype or in having a unit; Andromeda compares no such values, so it refuses the request
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9062_a_query_reaching_an_entity_of_mixed_types_or_shapes_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (first, second) = ("2026-11-06T08:00:00Z", "2026-11-06T08:30:00Z");
    for (kind, named) in [
        ("Crate", ["load", "Property", "Relationship"]),
        ("Label", ["load", "number", "string"]),
        ("Truck", ["load", "KGM", "no unit"]),
    ] {
        let id = namespace.urn(kind, 1)?;
        let entity_type = namespace.entity_type(kind)?;
        let load = |property: Property<Input>| {
            TemporalEntity::builder()
                .id(id.clone())
                .entity_type(entity_type.clone())
                .property("load", property)
        };
        let recorded = Property::builder(5).observed_at(first.parse()?);
        let (recorded, following) = match kind {
            "Crate" => (
                load(recorded.build()?).build()?,
                TemporalEntity::builder()
                    .id(id.clone())
                    .entity_type(entity_type.clone())
                    .relationship("load", Relationship::builder(namespace.urn("Pallet", 1)?).observed_at(second.parse()?))
                    .build()?,
            ),
            "Label" => (
                load(recorded.build()?).build()?,
                load(Property::builder("full").observed_at(second.parse()?).build()?).build()?,
            ),
            _ => (
                load(recorded.unit_code(UnitCode::Kgm).build()?).build()?,
                load(Property::builder(7).observed_at(second.parse()?).build()?).build()?,
            ),
        };
        // The typed body holds an Attribute in one family, so each instance is a write of its own.
        broker.temporal().create_or_update(&recorded).send().await?.created()?;
        broker.temporal().create_or_update(&following).send().await?.updated()?;
        expect_refused(&broker, (&id, &entity_type), &AskedAverage::default(), AggregationMethod::Max, &named).await?;
    }
    Ok(())
}
