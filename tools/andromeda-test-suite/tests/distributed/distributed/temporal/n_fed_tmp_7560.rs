//! A language filter is applied to the merged evolutions, whichever broker holds them.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    labelled_rooms::{hold_labels, read_alike},
    namespace::Namespace,
    nth::nth,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    query::{EntitySplitting, language_filter::LanguageFilter, q::Query, temporal_query},
};
use sonic_rs::{JsonValueTrait, pointer};

/// Pins: over a Room broker A holds and one broker B holds, both labelled north and noord at 08:00 and south and noord at
/// 09:00, Query Temporal Evolution with q=label[en]=="north" and lang=nl answers both Rooms, split or not, and Retrieve and
/// Query with lang=nl answer each label of both as a Property with the value noord whose lang is nl. With lang=nl the
/// `aggregatedValues` of both count two distinct labels, as they do without it, and are the same but for the identifier
/// Clause: 4.15, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: clause 5.7.4.4 applies the filters after the parts have been aggregated, and clause 4.15 converts what is
/// answered, so q and an aggregate read the label as it is recorded
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7560_a_language_filter_is_applied_to_the_merged_evolutions() -> Result<()> {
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
    let dutch: LanguageFilter = "nl".parse()?;
    let after = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)) };
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let page = reading
            .temporal()
            .query(after()?)
            .entity_type(&here.entity_type)
            .q(r#"label[en]=="north""#.parse::<Query>()?)
            .lang(dutch.clone())
            .split_entities(splitting)
            .send()
            .await?;
        for room in [&here, &there] {
            expect_that!(page.items(), contains(has_id(&room.id)), "{splitting:?}");
        }
        let in_dutch = property().value("noord").lang("nl");
        expect_that!(page.items(), each(has_evolution("label", each(in_dutch))), "{splitting:?}");
    }
    for room in [&here, &there] {
        let retrieved = reading.temporal().retrieve(&room.id).selection(after()?).lang(dutch.clone()).send().await?;
        let label = |position| nth(position, property().value("noord").lang("nl"));
        expect_that!(
            retrieved.body(),
            has_evolution("label", all!(len(eq(2)), label(0), label(1))),
            "{} retrieved",
            room.id
        );
    }
    let counting = [
        WINDOW.as_slice(),
        &[("format", "aggregatedValues"), ("aggrMethods", "distinctCount,totalCount")],
    ]
    .concat();
    for asking in [counting.clone(), [counting.as_slice(), &[("lang", "nl")]].concat()] {
        let [retrieved, queried] = read_alike(&broker, [&here, &there], &asking, &[]).await?;
        expect_that!(&retrieved[1], eq(&retrieved[0]), "{asking:?}");
        expect_that!(&queried[1], eq(&queried[0]), "{asking:?}");
        let count = retrieved[0].pointer(pointer!["label", "distinctCount", 0, 0]).and_then(JsonValueTrait::as_i64);
        expect_that!(count, some(eq(2)), "{asking:?}");
    }
    Ok(())
}
