//! A geo page beside a rare pattern spread through the identifier order pages by cursor and by offset to the counted
//! page's matches.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    rare_tag_fleet::{Placement, RareTagFleet},
};
use googletest::prelude::*;

/// Pins: among 10 500 Vehicles within one square, 200 of them at every 52nd identifier from the 52nd with `tag`
/// "v42z" and the others "x00y", Query Entities of type Vehicle within a Polygon holding the square with q
/// tag~="v42z", count=true and limit 1000 answers the 200 in identifier order and a total of 200; walked by cursor
/// from an empty `cursor` a hundred at a time it answers them in two full pages, the second linking no next page;
/// limit 100 at offsets 0 and 100 answers the first and the second hundred
/// Clause: 4.9, 4.10, 5.5.9.1, 5.5.9.2, 6.3.13
/// Recorded: clause 5.7.2 sets no order on the Entities a query without `orderBy` answers; Andromeda answers them in
/// the order of their identifiers, the order every page here is compared in
#[gtest]
#[tokio::test]
async fn o_qry_pag_9020_a_geo_page_beside_a_rare_pattern_walks_by_cursor_and_offset_to_the_counted_pages_matches_spread() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let fleet = RareTagFleet::create(&broker, &namespace, Placement::Spread).await?;
    let pages = fleet.pages(&broker).await?;
    expect_that!(pages.counted, eq(&fleet.tagged));
    expect_that!(pages.total, some(eq(200)));
    expect_that!(pages.paged.by_cursor, elements_are![len(eq(100)), len(eq(100))]);
    expect_that!(pages.paged.by_cursor.concat(), eq(&fleet.tagged));
    expect_that!(pages.paged.by_offset, elements_are![eq(&fleet.tagged[..100]), eq(&fleet.tagged[100..])]);
    Ok(())
}
