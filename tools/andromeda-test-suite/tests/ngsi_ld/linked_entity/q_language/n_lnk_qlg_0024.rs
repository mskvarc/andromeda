//! A hop whose inner term lists several values pages and counts the roots linked to any of them.

use andromeda_test_suite::{broker, identity_matcher::ids_in_order, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType},
    query::{Join, Locality, q},
};
use std::ops::RangeInclusive;

/// Stops the batch creates, more than a short walk visits, so a page of rare links is cut from the hop's candidates.
const STOPS: i32 = 1_200;

/// Pins: Query Entities with q servedBy{headSign}=="north","south" keeps every root linked to a Line whose headSign is
/// any of the listed values: 20 Stops past the first thousand page in identifier order with a total of 20, the 1 000
/// Stops of a value that fills the page from the start count 1 000 beside a value no Line holds, and three values
/// count 200 on an empty page
/// Clause: 4.5.23, 4.9, 5.5.9, 6.3.13
#[gtest]
#[tokio::test]
async fn n_lnk_qlg_0024_a_hop_whose_inner_term_lists_several_values_pages_and_counts_the_roots_linked_to_any_of_them() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let line_type = namespace.entity_type("Line")?;
    let stop_type = namespace.entity_type("Stop")?;
    let line = |name: &str| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn("Line", name)?)
            .entity_type(line_type.clone())
            .property("headSign", name)
            .build()?)
    };
    let line_of = |seq: i32| match seq {
        1..=1000 => "east",
        1001..=1010 => "north",
        1011..=1020 => "south",
        _ => "west",
    };
    let stop = |seq: i32| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn("Stop", format!("{seq:04}"))?)
            .entity_type(stop_type.clone())
            .property("seq", seq)
            .relationship("servedBy", namespace.urn("Line", line_of(seq))?)
            .build()?)
    };
    let lines = ["east", "north", "south", "west"].into_iter().map(line).collect::<Result<Vec<_>>>()?;
    broker.entities().batch_create(&lines).send().await?.done()?;
    let stops = (1..=STOPS).map(stop).collect::<Result<Vec<_>>>()?;
    for chunk in stops.chunks(400) {
        broker.entities().batch_create(chunk).send().await?.done()?;
    }
    let stop_ids = |seqs: RangeInclusive<i32>| seqs.map(|seq| namespace.urn("Stop", format!("{seq:04}"))).collect::<Result<Vec<_>, _>>();
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&stop_type)
        .q(q::attr("servedBy").linked("headSign").any_of(["north", "south"]))
        .join(Join::Inline)
        .join_level(1.try_into()?)
        .limit(15)
        .count(ResultsCount::Include)
        .locality(Locality::Local)
        .send()
        .await?;
    expect_that!(page.total(), some(eq(20)));
    expect_that!(page.items(), ids_in_order(&stop_ids(1001..=1015)?));
    let dense = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&stop_type)
        .q(q::attr("servedBy").linked("headSign").any_of(["east", "nowhere"]))
        .join(Join::Inline)
        .join_level(1.try_into()?)
        .limit(10)
        .count(ResultsCount::Include)
        .locality(Locality::Local)
        .send()
        .await?;
    expect_that!(dense.total(), some(eq(1000)));
    expect_that!(dense.items(), ids_in_order(&stop_ids(1..=10)?));
    let empty = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&stop_type)
        .q(q::attr("servedBy").linked("headSign").any_of(["north", "south", "west"]))
        .join(Join::Inline)
        .join_level(1.try_into()?)
        .limit(0)
        .count(ResultsCount::Include)
        .locality(Locality::Local)
        .send()
        .await?;
    expect_that!(empty.total(), some(eq(200)));
    expect_that!(empty.items(), is_empty());
    Ok(())
}
