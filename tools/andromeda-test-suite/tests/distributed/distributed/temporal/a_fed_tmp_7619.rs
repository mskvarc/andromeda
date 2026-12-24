//! A filter through a Relationship is answered over long histories on both sides of it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    namespace::Namespace,
    raw_temporal,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{DateTime, Property, Relationship, evolution::TemporalEntity};

/// How many instances of `parkedIn` the Vehicle holds, and of `temperature` the Parking most of them name, one a second.
const INSTANCES: u32 = 12_000;

/// The instant `second` seconds into 2026-11-06.
fn at(second: u32) -> Result<DateTime> {
    Ok(format!("2026-11-06T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60).parse()?)
}

/// Pins: under `temporal_linked_retrieval` broker E holds a Vehicle with 12,000 `parkedIn`, the first naming Parking 1,
/// whose temperature is -1, and every other Parking 2, whose 12,000 temperatures are all from 0. Query Temporal Evolution
/// with `q=parkedIn{temperature}==-1` answers before the broker gives the statement up, with the one instance that names
/// Parking 1, and counts one, and so does `q=nextTo{parkedIn{temperature}}==-1` of the Vehicle beside it
/// Clause: 5.7.4.4, 4.9
/// Recorded: Andromeda extension, not v1.9.1: clause 5.7.4.4 raises `BadRequestData` when filter conditions
/// indicate the use of Linked Entity retrieval; the `temporal_linked_retrieval` extension, on broker E alone,
/// admits the hop under the Core rules over the window of the request
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7619_a_filter_through_a_relationship_is_answered_over_long_histories() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::E)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let trailer_type = namespace.entity_type("Trailer")?;
    let parking_type = namespace.entity_type("Parking")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let parkings = [namespace.urn("Parking", 1)?, namespace.urn("Parking", 2)?];
    let [cold, warm] = &parkings;

    let parking = |id| TemporalEntity::builder().id(id).entity_type(parking_type.clone());
    let cold_parking = parking(cold.clone())
        .property("temperature", Property::builder(-1).observed_at(at(0)?))
        .build()?;
    broker.temporal().create_or_update(&cold_parking).send().await?;
    let warm_parking = (0..INSTANCES)
        .try_fold(parking(warm.clone()), |parking, second| -> Result<_> {
            Ok(parking.property("temperature", Property::builder(i64::from(second)).observed_at(at(second)?)))
        })?
        .build()?;
    broker.temporal().create_or_update(&warm_parking).send().await?;
    let vehicle = TemporalEntity::builder().id(vehicle_id.clone()).entity_type(vehicle_type.clone());
    let vehicle = (0..INSTANCES)
        .try_fold(vehicle, |vehicle, second| -> Result<_> {
            let parked_in = if second == 0 { cold } else { warm };
            Ok(vehicle.relationship("parkedIn", Relationship::builder(parked_in.clone()).observed_at(at(second)?)))
        })?
        .build()?;
    broker.temporal().create_or_update(&vehicle).send().await?;
    let trailer = TemporalEntity::builder()
        .id(namespace.urn("Trailer", 1)?)
        .entity_type(trailer_type.clone())
        .relationship("nextTo", Relationship::builder(vehicle_id.clone()).observed_at(at(0)?))
        .relationship("nextTo", Relationship::builder(warm.clone()).observed_at(at(1)?))
        .build()?;
    broker.temporal().create_or_update(&trailer).send().await?;

    for (entity_type, relationship, filter) in [
        (&vehicle_type, "parkedIn", "parkedIn{temperature}==-1"),
        (&trailer_type, "nextTo", "nextTo{parkedIn{temperature}}==-1"),
    ] {
        let query = [
            ("type", entity_type.as_str()),
            ("timerel", "after"),
            ("timeAt", "2026-11-06T00:00:00Z"),
            ("q", filter),
            ("join", "flat"),
            ("joinLevel", "2"),
        ];
        let listed = raw_temporal::query(&broker, &query).await?;
        expect_that!(listed.status(), eq(StatusCode::OK), "{filter}");
        expect_that!(listed.body(), json_count(&format!("$[0].{relationship}"), 1), "{filter}");
        expect_that!(
            listed.body(),
            json_exists(&format!("$[0].{relationship}[?(@.observedAt == '2026-11-06T00:00:00Z')]")),
            "{filter}"
        );
        let counting = [query.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
        let counted = raw_temporal::query(&broker, &counting).await?;
        expect_that!(counted.status(), eq(StatusCode::OK), "{filter}");
        expect_that!(counted.body(), json_equals(&format!("$[0].{relationship}.totalCount[0][0]"), 1), "{filter}");
    }
    Ok(())
}
