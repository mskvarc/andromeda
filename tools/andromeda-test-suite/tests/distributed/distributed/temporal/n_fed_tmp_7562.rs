//! A language filter converts the pairs of the simplified temporal representation, whichever broker holds them.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    labelled_rooms::{LABELS, hold_labels},
    namespace::Namespace,
    nth::nth,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
    values_matcher::{has_values, pair},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeKind, DateTime, NgsiLdMediaType, evolution::SimplifiedTemporalEntity},
    query::{language_filter::LanguageFilter, temporal_query},
};

/// Matches a Room whose `label` is a Property with two pairs of the text noord, at the instants of [`LABELS`].
fn labelled_in_dutch() -> Result<impl for<'a> Matcher<&'a SimplifiedTemporalEntity>> {
    let at = |position: usize| -> Result<DateTime> { Ok(format!("2026-11-06T{}:00:00Z", LABELS[position].0).parse()?) };
    Ok(has_values(
        "label",
        all!(
            len(eq(2)),
            nth(0, pair().value("noord").time(at(0)?)),
            nth(1, pair().value("noord").time(at(1)?))
        ),
    ))
}

/// Whether the `label` of `room` holds the pairs of a `LanguageProperty`.
fn holds_language_maps(room: &SimplifiedTemporalEntity) -> bool {
    room.attributes
        .iter()
        .any(|(name, values)| name.as_str() == "label" && values.kind() == AttributeKind::LanguageProperty && values.len() == 2)
}

/// Pins: over a Room broker A holds and one broker B holds, both labelled north and noord at 08:00 and south and noord at
/// 09:00, Retrieve and Query Temporal Evolution with `format=temporalValues` and lang=nl answer the label of both as a
/// Property whose `values` pair noord with 08:00 and with 09:00, and without lang as a `LanguageProperty` with two
/// `languageMaps` pairs
/// Clause: 4.15, 4.5.9, 5.7.3.3, 5.7.4.3
/// Recorded: clause 4.15 converts a `LanguageProperty` to a Property, and clause 4.5.9 has the object of a Property
/// "only contain" its `values`, so the language chosen is not named
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7562_a_language_filter_converts_the_pairs_of_temporal_values() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (here, there) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    hold_labels(&broker, &here).await?;
    hold_labels(&broker::client(BrokerRole::B)?, &there).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let temporal = reading.temporal();
    let after = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)) };
    for room in [&here, &there] {
        let retrieve = || -> Result<_> { Ok(temporal.retrieve_values(&room.id).selection(after()?)) };
        let converted = retrieve()?.lang("nl".parse::<LanguageFilter>()?).send().await?;
        expect_that!(converted.body(), labelled_in_dutch()?, "{} retrieved", room.id);
        let whole = retrieve()?.send().await?;
        expect_that!(holds_language_maps(whole.body()), eq(true), "{} retrieved without lang", room.id);
    }
    let query = || -> Result<_> { Ok(temporal.query_values(after()?).entity_type(&here.entity_type)) };
    let converted = query()?.lang("nl".parse::<LanguageFilter>()?).send().await?;
    expect_that!(converted.items(), len(eq(2)));
    expect_that!(converted.items(), each(labelled_in_dutch()?));
    let whole = query()?.send().await?;
    expect_that!(whole.items(), len(eq(2)));
    expect_that!(whole.items().iter().all(holds_language_maps), eq(true));
    Ok(())
}
