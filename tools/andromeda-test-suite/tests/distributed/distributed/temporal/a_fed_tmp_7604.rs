//! A split aggregate counts the Relationship instances a filter follows to an Entity a source holds.

use andromeda_test_suite::{
    body_json::{json_count, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{DateTime, EntityId, Property, Relationship, evolution::TemporalEntity},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
};

/// Pins: under `temporal_linked_retrieval` broker E holds the `parkedIn` of 08:00 and 09:00 of a Vehicle, the first
/// naming Parking 1, which broker E holds with the brand x, and the second Parking 2, which broker B alone holds with
/// the brand y, and broker B the ones of 10:00 and 11:00 naming the same two. Query Temporal Evolution with
/// `splitEntities`, a flat join and `q=parkedIn{brand}=="y"` answers the two instances that name Parking 2 and counts two,
/// and with `"x"` the other two
/// Clause: 5.7.4.4, 4.5.19, 4.9, 4.5.23
/// Recorded: Andromeda extension, not v1.9.1: clause 5.7.4.4 raises `BadRequestData` when filter conditions
/// indicate the use of Linked Entity retrieval; the `temporal_linked_retrieval` extension, on broker E alone,
/// admits the hop under the Core rules over the window of the request
#[gtest]
#[tokio::test]
async fn a_fed_tmp_7604_a_split_aggregate_counts_the_instances_that_link_to_an_entity_at_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_e = broker::client(BrokerRole::E)?;
    let broker_b = broker::client(BrokerRole::B)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let (vehicle_type, parking_type) = (namespace.entity_type("Vehicle")?, namespace.entity_type("Parking")?);
    let parkings = [namespace.urn("Parking", 1)?, namespace.urn("Parking", 2)?];
    let at = |hour: u32| -> Result<DateTime> { Ok(format!("2026-11-06T{hour:02}:00:00Z").parse()?) };
    let parked = |hours: [u32; 2]| -> Result<_> {
        let start = TemporalEntity::builder().id(vehicle_id.clone()).entity_type(vehicle_type.clone());
        Ok(parkings
            .iter()
            .zip(hours)
            .try_fold(start, |vehicle, (parking, hour)| -> Result<_> {
                Ok(vehicle.relationship("parkedIn", Relationship::builder(parking.clone()).observed_at(at(hour)?)))
            })?
            .build()?)
    };
    let branded = |id: &EntityId, brand: &str| -> Result<_> {
        Ok(TemporalEntity::builder()
            .id(id.clone())
            .entity_type(parking_type.clone())
            .property("brand", Property::builder(brand).observed_at(at(8)?))
            .build()?)
    };
    let [parking_1, parking_2] = &parkings;
    broker_e.temporal().create_or_update(&branded(parking_1, "x")?).send().await?;
    broker_b.temporal().create_or_update(&branded(parking_2, "y")?).send().await?;
    broker_e.temporal().create_or_update(&parked([8, 9])?).send().await?;
    broker_b.temporal().create_or_update(&parked([10, 11])?).send().await?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([
                EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?),
                EntityInfo::new(parking_type.clone()).with_id_pattern(namespace.id_pattern("Parking")?),
            ])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    broker_e.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker_e).registration(&namespace.registration_id(1)?);

    for (brand, hours) in [("y", ["09", "11"]), ("x", ["08", "10"])] {
        let filter = format!("parkedIn{{brand}}==\"{brand}\"");
        let query = [
            ("type", vehicle_type.as_str()),
            ("timerel", "after"),
            ("timeAt", "2026-11-06T00:00:00Z"),
            ("splitEntities", "true"),
            ("q", filter.as_str()),
            ("join", "flat"),
        ];
        let listing = raw_temporal::query(&broker_e, &query).await?;
        expect_that!(listing.body(), json_count("$[0].parkedIn", 2), "{filter}");
        for hour in hours {
            let observed = format!("$[0].parkedIn[?(@.observedAt == '2026-11-06T{hour}:00:00Z')]");
            expect_that!(listing.body(), json_exists(&observed), "{filter} at {hour}:00");
        }
        let counting = [query.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
        let counted = raw_temporal::query(&broker_e, &counting).await?;
        expect_that!(counted.body(), json_equals("$[0].parkedIn.totalCount[0][0]", 2), "{filter}");
    }
    Ok(())
}
