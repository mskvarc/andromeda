//! A String of one hour refuses the average of the Attribute over every hour, wherever its parts are held.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::Lists,
    refused_aggregate::expect_ineligible,
    shared_averages::{AskedAverage, rooms_at},
};
use googletest::prelude::*;
use ngsi_ld::model::{
    Property,
    Value,
    evolution::{AggregationMethod, TemporalEntity},
};

/// Pins: over a Room only broker B holds, with a level of the String low at 08:00 and of 5 at 09:00 under a name new to the
/// broker, and over one whose level of 5 at 09:00 the broker holds and broker B its String low at 08:00, Retrieve and
/// Query by GET and by POST as `aggregatedValues` avg per hour answer 400 `InvalidRequest` naming the level and avg, under
/// attrs and under pick
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7498_a_string_of_one_hour_refuses_the_average_of_every_hour() -> Result<()> {
    for shared in [false, true] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let broker_b = broker::client(BrokerRole::B)?;
        let room_id = namespace.urn("Room", 1)?;
        let room_type = namespace.entity_type("Room")?;
        let name = namespace.attribute("level")?.to_string();
        let level = |value: Value, observed: &str| -> Result<_> {
            Ok(TemporalEntity::builder()
                .id(room_id.clone())
                .entity_type(room_type.clone())
                .property(name.as_str(), Property::builder(value).observed_at(observed.parse()?)))
        };
        let string = level(Value::from("low"), "2026-11-06T08:00:00Z")?;
        if shared {
            let number = level(Value::from(5), "2026-11-06T09:00:00Z")?;
            broker.temporal().create_or_update(&number.build()?).send().await?.created()?;
            broker_b.temporal().create_or_update(&string.build()?).send().await?.created()?;
        } else {
            let both = string.property(name.as_str(), Property::builder(5).observed_at("2026-11-06T09:00:00Z".parse()?));
            broker_b.temporal().create_or_update(&both.build()?).send().await?.created()?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        for asked in [
            AskedAverage::naming(vec![name.parse()?]),
            AskedAverage::under(Lists::picking(&format!("id,type,{name}"))?),
        ] {
            expect_ineligible(&broker, (&room_id, &room_type), &asked, AggregationMethod::Avg, &name).await?;
        }
    }
    Ok(())
}
