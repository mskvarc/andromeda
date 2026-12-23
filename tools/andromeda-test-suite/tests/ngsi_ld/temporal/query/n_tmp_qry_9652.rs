//! An entity no single instance of which meets the filters is answered by its id and type.

use andromeda_test_suite::{
    broker,
    cursor_walk,
    evolution_matcher::has_evolution,
    identity_matcher::has_id,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::hourly,
    room_readings::{Reading, Room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{NormalizedTemporal, QueryMethod, QueryTemporalEvolution, ResultsCount},
    },
    model::{
        AttributeName,
        EntityId,
        EntityTypeName,
        OneOrMany,
        Property,
        evolution::{AggregationMethod, TemporalAttributeName, TemporalEntity},
    },
    query::{
        Locality,
        builders::SelectorTypeBuilder,
        q::{self, builders::QueryBuilder},
        temporal_query,
    },
};

/// What a page answers of one entity: its identifier, its types and the names of its Attributes.
type Answered = (EntityId, OneOrMany<EntityTypeName>, Vec<String>);

/// What a page answers of an entity `id`, typed `entity_type`, with the Attributes `names`.
fn answered<'n>(id: &EntityId, entity_type: &OneOrMany<EntityTypeName>, names: impl Iterator<Item = &'n AttributeName>) -> Answered {
    (id.clone(), entity_type.clone(), names.map(ToString::to_string).collect())
}

/// The filter each of whose conditions a temperature of a Room may meet apart from the other.
fn mild() -> QueryBuilder {
    q::attr("temperature").gt(20).and(q::attr("temperature").lt(30))
}

/// Pins: over Room 1 with temperatures of 10 and 35, Room 2 with 25, Room 3 with 10 and Room 4 with a humidity in the window
/// and temperatures of 10 and 35 before it, Query Temporal Evolution of Entities with q=temperature>20;temperature<30
/// answers Room 1 by its id and type and Room 2 with its temperature, and counts 2, by GET and by POST, without attrs and
/// with attrs=temperature, normalized, under lastN 1, as `temporalValues` and as `aggregatedValues` avg. With
/// attrs=humidity, which neither holds, it answers none and counts 0. Under limit 1 the first page holds Room 1 and the
/// next one Room 2 with the 25, by offset and by cursor
/// Clause: 5.7.4.4, 5.7.4.3, 4.9, 6.3.13, 5.5.9.1
/// Recorded: "the values filter query shall be checked against all the Attribute instances resulting from the initial
/// filtering performed by the temporal query", so the 10 and the 35 select Room 1 together, and its representation includes
/// "only the Attribute instances [...] which meet the temporal, query and geoquery restrictions", which neither does
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9652_an_entity_no_single_instance_of_which_meets_q_is_answered_by_its_id_and_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let rooms = [
        Room::of(&namespace, 1)?,
        Room::of(&namespace, 2)?,
        Room::of(&namespace, 3)?,
        Room::of(&namespace, 4)?,
    ];
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    rooms[0].hold(&broker, &[temperature(10, 8), temperature(35, 9)]).await?;
    rooms[1].hold(&broker, &[temperature(25, 8)]).await?;
    rooms[2].hold(&broker, &[temperature(10, 8)]).await?;
    let before = TemporalEntity::builder()
        .id(rooms[3].id.clone())
        .entity_type(rooms[3].entity_type.clone())
        .property("humidity", Property::builder(40).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(10).observed_at("2026-11-05T08:00:00Z".parse()?))
        .property("temperature", Property::builder(35).observed_at("2026-11-05T09:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&before).send().await?.created()?;
    let room_type = &rooms[0].entity_type;
    let reading = broker.with_accept(Accept::any());
    let window = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?)) };
    let typed = OneOrMany::one(room_type.clone());
    let selected = vec![
        (rooms[0].id.clone(), typed.clone(), Vec::new()),
        (rooms[1].id.clone(), typed, vec!["temperature".to_owned()]),
    ];
    for method in [QueryMethod::Get, QueryMethod::Post] {
        for (listed, expected) in [(None, &selected), (Some("temperature"), &selected), (Some("humidity"), &Vec::new())] {
            let attrs: Option<Vec<TemporalAttributeName>> = listed.map(|name| name.parse().map(|name| vec![name])).transpose()?;
            let asked = format!("by {method:?} with attrs {listed:?}");
            for window in [window()?, window()?.last_n(1)] {
                let page = reading
                    .temporal()
                    .query(window)
                    .entity_type(room_type)
                    .q(mild())
                    .maybe_attrs(attrs.clone())
                    .count(ResultsCount::Include)
                    .method(method)
                    .send()
                    .await?;
                let items: Vec<Answered> = page
                    .items()
                    .iter()
                    .map(|room| answered(&room.id, &room.entity_type, room.attributes.names()))
                    .collect();
                expect_that!((&items, page.total()), eq((expected, u64::try_from(expected.len()).ok())), "{asked}");
            }
            let page = reading
                .temporal()
                .query_values(window()?)
                .entity_type(room_type)
                .q(mild())
                .maybe_attrs(attrs.clone())
                .count(ResultsCount::Include)
                .method(method)
                .send()
                .await?;
            let items: Vec<Answered> = page
                .items()
                .iter()
                .map(|room| answered(&room.id, &room.entity_type, room.attributes.keys()))
                .collect();
            expect_that!((&items, page.total()), eq((expected, u64::try_from(expected.len()).ok())), "values {asked}");
            let page = reading
                .temporal()
                .query_aggregated(hourly(AggregationMethod::Avg)?)
                .entity_type(room_type)
                .q(mild())
                .maybe_attrs(attrs)
                .count(ResultsCount::Include)
                .method(method)
                .send()
                .await?;
            let items: Vec<Answered> = page
                .items()
                .iter()
                .map(|room| answered(&room.id, &room.entity_type, room.attributes.keys()))
                .collect();
            expect_that!((&items, page.total()), eq((expected, u64::try_from(expected.len()).ok())), "aggregated {asked}");
        }
    }

    let (mild, window, selector) = (mild().build()?, window()?.build()?, SelectorTypeBuilder::from(room_type).build()?);
    let paged = QueryTemporalEvolution::builder()
        .temporal_q(&window)
        .entity_type(&selector)
        .q(&mild)
        .locality(Locality::Local)
        .limit(1)
        .count(ResultsCount::Include)
        .format(NormalizedTemporal)
        .build();
    for first in [reading.send(&paged).await?, cursor_walk::first_page(&reading, &paged).await?.page] {
        expect_that!((first.items().len(), first.total()), eq((1, Some(2))));
        expect_that!(first.items(), nth(0, has_id(&rooms[0].id)));
        let second = reading.send(&first.next_page().or_fail()?).await?;
        expect_that!((second.items().len(), second.total()), eq((1, Some(2))));
        expect_that!(second.items(), nth(0, has_id(&rooms[1].id)));
        expect_that!(second.items(), nth(0, has_evolution("temperature", len(eq(1)))));
        expect_that!(second.next(), none());
    }
    Ok(())
}
