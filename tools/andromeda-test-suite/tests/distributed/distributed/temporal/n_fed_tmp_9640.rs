//! Of the Scopes one request states at a source, the one observed last is the Scope of the Entity on `createdAt`.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    instance_time::instance_time_at,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    scoped_rooms::{
        ScopeEvent::{self, Removed, Set},
        hold_scoped,
    },
    shared_averages::rooms_at,
    system_time::SystemMember,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::{DateTime, NgsiLdMediaType},
    query::{
        EntitySplitting,
        scope_query::ScopeQuery,
        temporal_query::{self, TemporalProperty},
    },
};

/// The Scopes one request states of a Room, and the one the Room is in from then on, if any.
const HISTORIES: [([ScopeEvent; 2], Option<&str>); 3] = [
    ([Set("/a", 7), Set("/b", 9)], Some("/b")),
    ([Set("/a", 7), Removed(9)], None),
    ([Removed(7), Set("/a", 9)], Some("/a")),
];

/// Pins: over Rooms the peer broker B holds a temperature of beside the Scopes one request states, /a and then /b, /a and
/// then none, and none and then /a, and broker A a later temperature of, Query Temporal Evolution of Entities over
/// `createdAt` with `scopeQ`, with split Entities and without, selects the first by /b alone, the second by neither and
/// the third by /a, from before the request and from after it
/// Clause: 4.18, 4.19, 5.7.4.4, 4.8
/// Recorded: the events of one request share their `createdAt`. Clause 4.18 makes a Scope valid "from the time it has been
/// set until the time it has been explicitly removed", which for all but the last event is no time on `createdAt`. Without
/// split Entities a window that opens after the request selects at broker B alone, which has nothing to answer in it
#[gtest]
#[tokio::test]
async fn n_fed_tmp_9640_of_the_scopes_of_one_request_at_a_source_the_last_is_the_one_queried() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for (number, (events, stays)) in (1..).zip(HISTORIES) {
        let room = Room::of(&namespace, number)?;
        hold_scoped(&room, &broker_b, &events, &[8]).await?;
        room.hold(&broker, &[Reading::new("temperature", 10, 10)]).await?;
        let held = reader.temporal().retrieve(&room.id).system_attributes(SystemAttributes::Include).send().await?;
        let second_write: DateTime = instance_time_at(held.body(), &"temperature".parse()?, 1, SystemMember::CreatedAt)?;
        for (opening, splitting) in [
            ("2020-01-01T00:00:00Z".parse()?, EntitySplitting::Split),
            ("2020-01-01T00:00:00Z".parse()?, EntitySplitting::Whole),
            (second_write, EntitySplitting::Split),
        ] {
            for scope in ["/a", "/b"] {
                let page = reader
                    .temporal()
                    .query(temporal_query::after(opening).time_property(TemporalProperty::CreatedAt))
                    .entity_type(&room.entity_type)
                    .ids([room.id.clone()])
                    .scope_q(scope.parse::<ScopeQuery>()?)
                    .split_entities(splitting)
                    .send()
                    .await?;
                expect_that!(
                    page.items(),
                    len(eq(usize::from(stays == Some(scope)))),
                    "{scope}: {events:?} from {opening} {splitting:?}"
                );
            }
        }
    }
    Ok(())
}
