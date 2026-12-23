//! The later version of an instance two brokers hold is the one in effect.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    namespace::Namespace,
    room_readings::Room,
    shared_averages::numbered_rooms_at,
    zoned_rooms::{SPEEDS, answer, expect_zone_averages, hold, source},
};
use googletest::prelude::*;

/// Pins: a Room moves 10 at 07:00, 20 at 09:00 and 30 at 11:00 at the broker, and its zone is recorded here and at a source
/// under one `instanceId`, by one of them as north from 08:00 and by the other as south from 10:00, whichever of them has
/// the later one. Retrieve and Query as `groupedValues` with attrs=speed and aggrGroupBy=zone answer the average 15 under
/// `@none` and 30 under south
/// Clause: 4.5.5.3, 4.5.7, 5.7.3.4, 5.7.4.4, 4.5.19
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. An `instanceId` names one instance,
/// which has the version observed last, so the older one is in effect at no instant
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9790_the_later_version_of_an_instance_is_the_one_in_effect() -> Result<()> {
    let broker = broker::front()?;
    let source = source().await?;
    let zone = |namespace: &Namespace, name: &str, hour: &str| {
        let id = namespace.urn_text("instance", 1);
        format!(r#""zone": [{{"type": "Property", "value": "{name}", "observedAt": "2026-11-06T{hour}:00:00Z", "instanceId": "{id}"}}]"#)
    };
    for (here, there) in [(("north", "08"), ("south", "10")), (("south", "10"), ("north", "08"))] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        hold(&broker, &room, &format!("{SPEEDS}, {}", zone(&namespace, here.0, here.1))).await?;
        answer(&source, &room, "zone", "after", &zone(&namespace, there.0, there.1)).await?;
        broker
            .registrations()
            .register(&numbered_rooms_at(&namespace, 1, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        expect_zone_averages(&broker, &room, "2026-11-06T00:00:00Z", &[("@none", 15), ("south", 30)]).await?;
    }
    Ok(())
}
