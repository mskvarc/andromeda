//! A Date operand compares as the day it names, year 0000 included.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Date, Entity, NgsiLdMediaType, Property},
    query::q,
};

/// Pins: over a Visit whose `day` is "2024-02-29" beside `valueType` Date, Query Entities answers it for q
/// day==2024-02-29 and for q day>0000-01-01, and answers nothing for q day==2024-03-01 and for q day>2024-02-29
/// Clause: 4.6.3, 4.9, 5.7.2
/// Recorded: clause 4.6.3 writes a Date's year in four digits, and the year before year 1 is 0000
#[gtest]
#[tokio::test]
async fn n_qry_qlg_9678_a_date_operand_compares_as_the_day_it_names_year_0000_included() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let visit_type = namespace.entity_type("Visit")?;
    let visit_id = namespace.urn("Visit", "leap-day")?;
    let visit = Entity::builder()
        .id(visit_id.clone())
        .entity_type(visit_type.clone())
        .property("day", Property::builder("2024-02-29").value_type("Date".parse()?))
        .build()?;
    broker.entities().create(&visit).send().await?.done()?;
    let accept = Accept::new(NgsiLdMediaType::Json);
    let leap_day: Date = "2024-02-29".parse()?;
    let next_day: Date = "2024-03-01".parse()?;
    let year_zero: Date = "0000-01-01".parse()?;
    for (query, selected) in [
        (q::attr("day").eq(leap_day).build()?, true),
        (q::attr("day").gt(year_zero).build()?, true),
        (q::attr("day").eq(next_day).build()?, false),
        (q::attr("day").gt(leap_day).build()?, false),
    ] {
        let page = broker
            .with_accept(accept.clone())
            .entities()
            .query()
            .entity_type(&visit_type)
            .q(query)
            .send()
            .await?;
        if selected {
            expect_that!(page.items(), elements_are![has_id(&visit_id)]);
        } else {
            expect_that!(page.items(), len(eq(0)));
        }
    }
    Ok(())
}
