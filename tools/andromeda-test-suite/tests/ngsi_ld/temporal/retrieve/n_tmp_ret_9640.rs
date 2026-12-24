//! The Scopes one request states at several points in time stay apart on `createdAt` and `modifiedAt`.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    room_readings::Room,
    scoped_rooms::{
        ScopeEvent::{Removed, Set},
        expect_scopes,
        hold_scoped,
    },
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::NgsiLdMediaType,
    query::temporal_query::{self, TemporalProperty},
};

/// Pins: over a Room one request puts in the Scope /a at 07:00 and in /b at 09:00, and one it puts in /a at 07:00 and in
/// none from 09:00 on, Retrieve Temporal Evolution over `createdAt` and over `modifiedAt` answers both events, each with
/// its `observedAt`
/// Clause: 4.18, 4.5.6, 4.5.7, 4.8, 5.7.3.4
/// Recorded: the broker gives the events of one request one `createdAt` and one `modifiedAt`. Clause 4.5.7 has each
/// instance represent the Property "at a particular point in time", so the events stay two
#[gtest]
#[tokio::test]
async fn n_tmp_ret_9640_the_scopes_of_one_request_stay_apart_on_created_at() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for (number, events) in (1..).zip([[Set("/a", 7), Set("/b", 9)], [Set("/a", 7), Removed(9)]]) {
        let room = Room::of(&namespace, number)?;
        hold_scoped(&room, &broker, &events, &[8]).await?;
        for property in [TemporalProperty::CreatedAt, TemporalProperty::ModifiedAt] {
            let retrieved = reader
                .temporal()
                .retrieve(&room.id)
                .selection(temporal_query::after("2020-01-01T00:00:00Z".parse()?).time_property(property))
                .system_attributes(SystemAttributes::Include)
                .send()
                .await?;
            expect_scopes(retrieved.body(), &events)?;
        }
    }
    Ok(())
}
