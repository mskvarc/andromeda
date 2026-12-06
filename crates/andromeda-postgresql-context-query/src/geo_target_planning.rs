//! How a statement the plan cache would plan is planned when its geo-query
//! reads a named `GeoProperty` (clause 4.10).
//!
//! A geo-query on a `GeoProperty` other than `location` reads the box hits of
//! its instance rows through the value-geometry index, over the instances of
//! every type, and looks up each box hit's Entity for its types. A generic
//! plan, which cannot know the reference, expects a handful of box hits and
//! reads them all, where a plan made with the bound values walks the members
//! of a rare type and probes each. The plan cache adopts the generic plan after
//! five executions, its estimated cost far below the custom plans'. Among
//! 2 000 Entities of one type beside 510 000 of others located by the same
//! `GeoProperty`, where the generic plan reads 42 319 box hits for the 22 of
//! them in a box, a request for their counted page then takes 236 ms against
//! 23 ms planned with its values, one for their total 217 ms against 21 ms,
//! and one for the page ordered by `createdAt` 232 ms against 20 ms, where
//! planning with the values takes 0.6 to 0.8 ms. The hoisted `location` is
//! tested on the search row beside the Entity's types and answers in 3 to
//! 7 ms on either plan.

use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_query::{geo_target::GeoTarget, query_names::QueryNames};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;

/// How a statement of `query` planned `planning` is planned once its
/// geo-query is weighed: one the plan cache would plan
/// ([`StatementPlanning::Cached`]) is planned with its bound values when the
/// geo-query reads a named `GeoProperty`'s instance rows
/// ([`GeoTarget::Instances`]). Every other planning keeps `planning`, as does
/// a statement whose geo-query reads `location` or an unrecorded
/// `GeoProperty`, and one with no geo-query.
pub(crate) fn geo_target_planning(planning: StatementPlanning, query: &CompiledEntityQuery, names: &QueryNames) -> StatementPlanning {
    let target = query.selection.geo.as_ref().map(|geo| GeoTarget::of(geo, &names.attributes));
    match (planning, target) {
        (StatementPlanning::Cached, Some(GeoTarget::Instances(_))) => StatementPlanning::BoundValues,
        (StatementPlanning::Cached, Some(GeoTarget::Location(_) | GeoTarget::Unrecorded) | None)
        | (
            StatementPlanning::BoundValues
            | StatementPlanning::GatedBranches
            | StatementPlanning::GenericSerial
            | StatementPlanning::BoundedStreams
            | StatementPlanning::Generic,
            Some(GeoTarget::Location(_) | GeoTarget::Instances(_) | GeoTarget::Unrecorded) | None,
        ) => planning,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_total::EntityTotal,
        geo_page_fixtures::{OBSERVATION_SPACE, built, first_page, ordering_term, own_value, past_first_sensor, reference_reading, sensors_within_square},
    };
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        ordering::ordering_direction::OrderingDirection,
        page_window::PageWindow,
    };
    use andromeda_postgresql_query::geo_reference::ReferenceReading;
    use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
    use pretty_assertions::assert_eq;

    /// The Sensors whose `geoproperty` lies within the square.
    fn within_square_by(geoproperty: &str) -> CompiledEntityQuery {
        let mut query = sensors_within_square();
        query.selection.geo.as_mut().expect("a geo-query").geoproperty = geoproperty.parse().expect("valid attribute name");
        query
    }

    /// The Sensors whose `observationSpace` lies within the square.
    fn observed_within_square() -> CompiledEntityQuery {
        within_square_by(OBSERVATION_SPACE)
    }

    /// The empty offset page `limit=0` asks for, whose total is the count
    /// alone.
    fn total_only() -> PageWindow {
        PageWindow::offset(0, 0)
    }

    #[test]
    fn a_counted_page_of_a_named_geoproperty_is_planned_with_its_bound_values() {
        let page = built(&observed_within_square(), &first_page(), CountPolicy::Emit);
        assert!(matches!(page.total, EntityTotal::OnPageRows { .. }));
        assert_eq!(page.planning, StatementPlanning::BoundValues);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
    }

    /// An empty page carries no total, so the count runs on its own after it.
    #[test]
    fn a_total_of_a_named_geoproperty_is_planned_with_its_bound_values() {
        let page = built(&observed_within_square(), &total_only(), CountPolicy::Emit);
        assert_eq!(page.planning, StatementPlanning::BoundValues);
        assert_eq!(page.total_planning, StatementPlanning::BoundValues);
        let EntityTotal::OnPageRows { uncounted } = page.total else {
            panic!("an offset page carries its total when it has rows");
        };
        assert_eq!(reference_reading(&uncounted.count), ReferenceReading::Inline);
    }

    /// Clause 6.3.13: past a cursor the total is a count of its own, beside
    /// the geo page planned once per connection.
    #[test]
    fn a_continued_page_of_a_named_geoproperty_counts_with_its_bound_values() {
        let page = built(&observed_within_square(), &past_first_sensor(), CountPolicy::Emit);
        assert_eq!(page.planning, StatementPlanning::GenericSerial);
        assert_eq!(page.total_planning, StatementPlanning::BoundValues);
        let EntityTotal::Counted(total) = page.total else {
            panic!("past a cursor the total is a count of its own");
        };
        assert_eq!(reference_reading(&total.count), ReferenceReading::Inline);
    }

    #[test]
    fn an_ordered_page_of_a_named_geoproperty_is_planned_with_its_bound_values() {
        let mut query = observed_within_square();
        query.ordering.terms = vec![ordering_term(own_value("https://example.com/temperature"), OrderingDirection::Asc)];
        let page = built(&query, &first_page(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::BoundValues);
        assert_eq!(reference_reading(&page.select), ReferenceReading::Inline);
    }

    #[test]
    fn a_counted_location_page_and_its_total_keep_the_plan_cache() {
        for (name, window) in [("counted page", first_page()), ("total", total_only())] {
            let page = built(&sensors_within_square(), &window, CountPolicy::Emit);
            assert_eq!(page.planning, StatementPlanning::Cached, "{name}");
            assert_eq!(page.total_planning, StatementPlanning::Cached, "{name}");
        }
    }

    /// No Entity conveys a `GeoProperty` the dictionary never recorded, so
    /// the statement reads nothing a plan could misjudge.
    #[test]
    fn a_counted_page_of_an_unrecorded_geoproperty_keeps_the_plan_cache() {
        let page = built(&within_square_by("https://example.com/neverRecorded"), &first_page(), CountPolicy::Emit);
        assert_eq!(page.planning, StatementPlanning::Cached);
        assert_eq!(page.total_planning, StatementPlanning::Cached);
    }
}
