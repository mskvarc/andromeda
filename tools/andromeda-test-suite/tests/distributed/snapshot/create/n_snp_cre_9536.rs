//! A temporal capture keeps the createdAt, modifiedAt and deletedAt of what it retrieved, held here or at a source.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    evolution_matcher::instance_id_at,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    scoped_rooms::{ScopeEvent::Set, hold_scoped},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::{Attribute, Property},
    query::temporal_query::{TemporalProperty, TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: broker A holds Room 1 and Room 3, and the peer broker B Room 2 and Room 3, each with a Scope and two temperatures,
/// the first of which was modified after it was created, and a humidity that was deleted. A Snapshot with one temporal
/// query over `observedAt` and one over `deletedAt` answers both with `sysAttrs`, and the first over `createdAt` and
/// `modifiedAt` too, as the live queries do, every `createdAt`, `modifiedAt` and `deletedAt` included
/// Clause: 5.16.1.4, 5.7.4.4, 4.8, 4.5.7, 4.5.8, 4.18
#[gtest]
#[tokio::test]
async fn n_snp_cre_9536_a_temporal_capture_keeps_the_system_times_of_what_it_retrieved() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for (holder, number, hour) in [(&broker, 1, 8), (&broker_b, 2, 9), (&broker, 3, 10), (&broker_b, 3, 11)] {
        let room = Room::of(&namespace, number)?;
        hold_scoped(&room, holder, &[Set("/a", hour)], &[hour, hour + 5]).await?;
        let held = holder.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
        let first = instance_id_at(held.body(), &"temperature".parse()?, 0)?;
        let corrected = Attribute::from(Property::builder(77).observed_at(format!("2026-11-06T{hour:02}:00:00Z").parse()?).build()?);
        holder
            .temporal()
            .modify_instance(&room.id, &"temperature".parse()?, &first, &corrected)
            .send()
            .await?;
        holder
            .temporal()
            .create_or_update(&room.evolution(&[Reading::new("humidity", 40, hour)])?)
            .send()
            .await?;
        holder.entities().delete_attribute(&room.id, &"humidity".parse()?).send().await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let rooms = Room::of(&namespace, 1)?.entity_type;
    let observed = || Ok(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?));
    let over = |property| Ok(TemporalQuery::after("2020-01-01T00:00:00Z".parse()?).with_time_property(property));
    let captured: [Result<TemporalQuery>; 2] = [observed(), over(TemporalProperty::DeletedAt)];
    let queries = captured
        .into_iter()
        .map(|window| Ok(QueryDocument::temporal_builder(window?).entities([rooms.as_str()]).build()?))
        .collect::<Result<Vec<_>>>()?;
    let reader = broker.with_accept(Accept::any());
    let read: [Result<TemporalQuery>; 4] = [
        observed(),
        over(TemporalProperty::DeletedAt),
        over(TemporalProperty::CreatedAt),
        over(TemporalProperty::ModifiedAt),
    ];
    let read = read.into_iter().collect::<Result<Vec<_>>>()?;
    let mut live = Vec::new();
    for window in &read {
        // Clone: the same query is sent under the Snapshot.
        let page = reader
            .temporal()
            .query(window.clone())
            .entity_type(&rooms)
            .system_attributes(SystemAttributes::Include)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(3)), "{window:?}");
        live.push(page);
    }
    let snapshot_id = capture(&broker, &namespace, queries).await?;
    for (window, live) in read.into_iter().zip(live) {
        let label = format!("{window:?}");
        let page = reader
            .on_snapshot(&snapshot_id)
            .temporal()
            .query(window)
            .entity_type(&rooms)
            .system_attributes(SystemAttributes::Include)
            .send()
            .await?;
        expect_that!(page.items(), eq(live.items()), "{label}");
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
