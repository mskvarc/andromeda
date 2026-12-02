//! A conjunction of two common terms pages by cursor and by offset to the counted page's matches.

use andromeda_test_suite::{broker, common_terms_fleet::CommonTermsFleet, namespace::Namespace};
use googletest::prelude::*;

/// Pins: among 3 600 Vehicles, `speed` cycling from 0 to 199 with the identifier and `status` "moving" on every second
/// one, Query Entities of type Vehicle with q speed>107;status=="moving", count=true and limit 1000 answers the 828
/// both terms keep in identifier order and a total of 828; walked by cursor from an empty `cursor` a hundred at a time
/// it answers them in eight full pages and a ninth of 28 that links no next page; limit 100 at the offsets 0 to 800
/// answers each hundred of them in turn
/// Clause: 4.9, 5.5.9.1, 5.5.9.2, 6.3.13
/// Recorded: clause 5.7.2 sets no order on the Entities a query without `orderBy` answers; Andromeda answers them in
/// the order of their identifiers, the order every page here is compared in
#[gtest]
#[tokio::test]
async fn o_qry_pag_9022_a_conjunction_of_two_common_terms_pages_by_cursor_and_offset_as_the_counted_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let fleet = CommonTermsFleet::create(&broker, &namespace).await?;
    let pages = fleet.pages(&broker).await?;
    expect_that!(pages.counted, eq(&fleet.matching));
    expect_that!(pages.total, some(eq(828)));
    expect_that!(pages.paged.by_cursor.len(), eq(9));
    expect_that!(pages.paged.by_cursor.iter().take(8).all(|page| page.len() == 100), eq(true));
    expect_that!(pages.paged.by_cursor.concat(), eq(&fleet.matching));
    expect_that!(pages.paged.by_offset.len(), eq(9));
    expect_that!(pages.paged.by_offset.concat(), eq(&fleet.matching));
    Ok(())
}
