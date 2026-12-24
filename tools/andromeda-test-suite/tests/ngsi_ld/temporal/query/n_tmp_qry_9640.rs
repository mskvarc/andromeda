//! Of the Scopes one request states, the one observed last is the Scope of the Entity on `createdAt` and `modifiedAt`.

use andromeda_test_suite::{
    broker,
    instance_time::instance_time_at,
    namespace::Namespace,
    room_readings::{Reading, Room},
    scoped_rooms::{
        ScopeEvent::{self, Removed, Set},
        expect_scopes,
        hold_scoped,
    },
    system_time::SystemMember,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::{DateTime, NgsiLdMediaType},
    query::{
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

/// Pins: over Rooms one request puts in the Scope /a and then in /b, in /a and then in none, and in none and then in /a,
/// Query Temporal Evolution of Entities over `createdAt` and over `modifiedAt` with `scopeQ` selects the first by /b alone,
/// the second by neither and the third by /a, from before the request and from after it. Without `scopeQ` a window that
/// opens after the request answers the last event alone
/// Clause: 4.18, 4.19, 5.7.4.4, 4.8
/// Recorded: the events of one request share their `createdAt` and their `modifiedAt`. Clause 4.18 makes a Scope valid
/// "from the time it has been set until the time it has been explicitly removed", which for all but the last event is no
/// time on these Temporal Properties, and clause 4.19 selects "only those Entities that are within the specified Scope(s)"
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9640_of_the_scopes_of_one_request_the_last_is_the_one_queried() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for (number, (events, stays)) in (1..).zip(HISTORIES) {
        let room = Room::of(&namespace, number)?;
        hold_scoped(&room, &broker, &events, &[8]).await?;
        broker
            .temporal()
            .create_or_update(&room.evolution(&[Reading::new("temperature", 10, 10)])?)
            .send()
            .await?;
        let held = reader.temporal().retrieve(&room.id).system_attributes(SystemAttributes::Include).send().await?;
        let second_write: DateTime = instance_time_at(held.body(), &"temperature".parse()?, 1, SystemMember::CreatedAt)?;
        for (opening, listed) in [("2020-01-01T00:00:00Z".parse()?, events.as_slice()), (second_write, &events[1..])] {
            for property in [TemporalProperty::CreatedAt, TemporalProperty::ModifiedAt] {
                let asked = format!("{events:?} from {opening} on {property:?}");
                let window = || temporal_query::after(opening).time_property(property);
                for scope in ["/a", "/b"] {
                    let page = reader
                        .temporal()
                        .query(window())
                        .entity_type(&room.entity_type)
                        .ids([room.id.clone()])
                        .scope_q(scope.parse::<ScopeQuery>()?)
                        .send()
                        .await?;
                    expect_that!(page.items(), len(eq(usize::from(stays == Some(scope)))), "{scope}: {asked}");
                }
                let page = reader
                    .temporal()
                    .query(window())
                    .entity_type(&room.entity_type)
                    .ids([room.id.clone()])
                    .send()
                    .await?;
                expect_scopes(page.items().first().or_fail()?, listed)?;
            }
        }
    }
    Ok(())
}
