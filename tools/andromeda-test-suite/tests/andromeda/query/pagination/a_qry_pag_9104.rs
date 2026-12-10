//! A conjunction of two common terms over a table vacuumed since its last change pages by cursor and by offset to the
//! counted page's matches.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    common_terms_fleet::{CommonTermsFleet, INSTANCES},
    eventually::{Poll, eventually},
    namespace::Namespace,
    table_statistics::{TableStatistics, TenantTable},
    tenant_management::database_of,
};
use googletest::prelude::*;
use std::time::Duration;

/// The longest the test waits for the server's statistics to count every row the fleet wrote and for a vacuum
/// after which no dead row is counted: a session reports its counts up to about ten seconds after it falls idle, so
/// a count reported after one vacuum waits for the next.
const STATISTICS_WAIT: Duration = Duration::from_secs(60);

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding 3 600 Vehicles, `speed`
/// cycling from 0 to 199 with the identifier and `status` "moving" on every second one, once the server's statistics
/// count the 7 200 attribute instances and `current_attributes` was vacuumed until they count no dead row, Query Entities of type Vehicle with q
/// speed>107;status=="moving", count=true and limit 1000 answers the 828 both terms keep in identifier order and a
/// total of 828; walked by cursor from an empty `cursor` a hundred at a time it answers them in eight full pages and
/// a ninth of 28 that links no next page; limit 100 at the offsets 0 to 800 answers each hundred of them in turn
/// Clause: 4.9, 5.5.9.1, 5.5.9.2, 6.3.13
/// Tenant: private (the subject is the statistics of a whole table of the tenant's database)
/// Recorded: Andromeda deployment, not v1.9.1: an uncounted page whose first `q` term a B-tree yields walks the
/// selection past one hash of that term's keys before any other walk while the table holding them changed in at
/// most one row in 128 since its last vacuum; clause 5.7.2 sets no order on the Entities a query without `orderBy`
/// answers, and Andromeda answers them in the order of their identifiers, the order every page here is compared in
#[gtest]
#[tokio::test]
async fn a_qry_pag_9104_a_conjunction_of_two_common_terms_over_a_vacuumed_table_pages_by_cursor_and_offset_as_the_counted_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let fleet = CommonTermsFleet::create(&tenant, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let statistics = TableStatistics::of(BrokerRole::Durable, &database)?;
    eventually(STATISTICS_WAIT, || async {
        match statistics.tuples(TenantTable::CurrentAttributes).await {
            Ok(counts) if counts.live >= INSTANCES => Poll::Ready(()),
            Ok(counts) => Poll::Pending(counts.to_string()),
            Err(error) => Poll::Pending(error.to_string()),
        }
    })
    .await?;
    eventually(STATISTICS_WAIT, || async {
        if let Err(error) = statistics.vacuum(TenantTable::CurrentAttributes).await {
            return Poll::Pending(error.to_string());
        }
        match statistics.tuples(TenantTable::CurrentAttributes).await {
            Ok(counts) if counts.dead == 0 => Poll::Ready(()),
            Ok(counts) => Poll::Pending(counts.to_string()),
            Err(error) => Poll::Pending(error.to_string()),
        }
    })
    .await?;
    let pages = fleet.pages(&tenant).await?;
    expect_that!(pages.counted, eq(&fleet.matching));
    expect_that!(pages.total, some(eq(828)));
    expect_that!(pages.paged.by_cursor.len(), eq(9));
    expect_that!(pages.paged.by_cursor.iter().take(8).all(|page| page.len() == 100), eq(true));
    expect_that!(pages.paged.by_cursor.concat(), eq(&fleet.matching));
    expect_that!(pages.paged.by_offset.len(), eq(9));
    expect_that!(pages.paged.by_offset.concat(), eq(&fleet.matching));
    Ok(())
}
