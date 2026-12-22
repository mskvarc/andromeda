//! The Rooms a split temporal query selects by its `attrs`, read as instances and as aggregates, by GET and by POST alike
//! (clauses 5.7.4.3 and 5.7.4.4).

use crate::{broker::BrokerClient, projected_rooms::hourly};
use googletest::prelude::*;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{QueryMethod, ResultsCount},
    },
    model::{
        EntityId,
        EntityTypeName,
        evolution::{AggregationMethod, TemporalAttributeName},
    },
    query::{EntitySplitting, q, temporal_query},
};

/// A Room and the names of the attributes an answer holds of it, in order.
pub type SelectedRoom<'r> = (&'r EntityId, &'r [&'r str]);

/// Requires Query Temporal Evolution of Entities of the Rooms of `room_type` with `splitEntities` true, `attrs` naming
/// `named` and the `q` humidity>`above` when it is given, to answer the Rooms `selected` in the order of their ids, each
/// with those attributes alone, and to count them: as normalized instances and as an hourly `totalCount`, by GET and by
/// POST.
///
/// # Errors
///
/// Returns an error when a query is refused.
pub async fn expect_selected(
    broker: &BrokerClient,
    room_type: &EntityTypeName,
    named: &[&str],
    above: Option<i64>,
    selected: &[SelectedRoom<'_>],
) -> Result<()> {
    let attrs = named.iter().map(|name| name.parse()).collect::<Result<Vec<TemporalAttributeName>, _>>()?;
    let filter = || above.map(|humidity| q::attr("humidity").gt(humidity));
    let expected: Vec<(String, Vec<String>)> = selected
        .iter()
        .map(|(id, names)| (id.to_string(), names.iter().map(|name| (*name).to_owned()).collect()))
        .collect();
    let reading = broker.with_accept(Accept::any());
    for method in [QueryMethod::Get, QueryMethod::Post] {
        let page = reading
            .temporal()
            .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
            .entity_type(room_type)
            .attrs(attrs.clone())
            .maybe_q(filter())
            .split_entities(EntitySplitting::Split)
            .count(ResultsCount::Include)
            .method(method)
            .send()
            .await?;
        let mut answered: Vec<(String, Vec<String>)> = page
            .items()
            .iter()
            .map(|room| (room.id.to_string(), in_order(room.attributes.iter().map(|(name, _)| name.to_string()))))
            .collect();
        answered.sort_unstable();
        expect_that!(answered, eq(&expected), "instances by {method:?} under {named:?}");
        expect_that!(
            page.total(),
            some(eq(u64::try_from(expected.len())?)),
            "instances by {method:?} under {named:?}"
        );
        let page = reading
            .temporal()
            .query_aggregated(hourly(AggregationMethod::TotalCount)?)
            .entity_type(room_type)
            .attrs(attrs.clone())
            .maybe_q(filter())
            .split_entities(EntitySplitting::Split)
            .count(ResultsCount::Include)
            .method(method)
            .send()
            .await?;
        let mut answered: Vec<(String, Vec<String>)> = page
            .items()
            .iter()
            .map(|room| (room.id.to_string(), in_order(room.attributes.keys().map(ToString::to_string))))
            .collect();
        answered.sort_unstable();
        expect_that!(answered, eq(&expected), "aggregates by {method:?} under {named:?}");
        expect_that!(
            page.total(),
            some(eq(u64::try_from(expected.len())?)),
            "aggregates by {method:?} under {named:?}"
        );
    }
    Ok(())
}

/// `names` in order.
fn in_order(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = names.collect();
    names.sort_unstable();
    names
}
