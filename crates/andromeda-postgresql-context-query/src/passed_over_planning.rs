//! How a statement that passes over linked entities is planned (clauses 4.3.6.7 and
//! 5.7.2.4).
//!
//! With split Entities the hops of a `q` pass over the entities assembled from
//! their parts, up to the ten thousand one query gathers, and a listing of the
//! entities a Relationship names passes over them too. PostgreSQL looks an
//! identifier up in such an array by a hash only where the plan holds the array.
//! A plan made without the values compares each linked entity with every
//! identifier, and the plan cache prefers it, since it prices the array at ten
//! elements.
//!
//! So every statement whose filter or chain passes over some is planned with its bound
//! values, whatever its shape, and one that passes over none keeps its planning.

use andromeda_ngsi_ld_query::entity_selection::EntitySelection;
use andromeda_postgresql_query::q_predicate::linked_target::TargetPage;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;

/// How a statement filtered by the `q` of `selection`, planned `planning` before
/// its hops are weighed, is planned.
pub(crate) fn passed_over_planning(planning: StatementPlanning, selection: &EntitySelection) -> StatementPlanning {
    let passes_over = selection.q.as_ref().is_some_and(|q| q.reading().passes_over_entities());
    if passes_over { with_bound_values(planning) } else { planning }
}

/// How the listing of `page` of the entities a Relationship names, planned `planning`
/// before the identifiers it holds are weighed, is planned. Beside the entities a
/// Relationship is not read on, those listed whatever their types are compared one by
/// one.
pub(crate) fn listing_planning(planning: StatementPlanning, page: &TargetPage<'_>) -> StatementPlanning {
    if page.names_entities() { with_bound_values(planning) } else { planning }
}

/// `planning` made with the bound values, its other settings kept.
const fn with_bound_values(planning: StatementPlanning) -> StatementPlanning {
    match planning {
        StatementPlanning::Cached | StatementPlanning::BoundValues => StatementPlanning::BoundValues,
        StatementPlanning::GenericSerial | StatementPlanning::BoundedStreams | StatementPlanning::GatedBranches => StatementPlanning::GatedBranches,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::build_ids_query,
        entity_total::EntityTotal,
        geo_page_fixtures::{built, by_distance, filtered, first_page, names, ordering_term, own_value, past_first_sensor, sensors, sensors_and_gateways},
        horizon_read::horizon_read,
        linked_targets::build_linked_targets,
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        filter::{
            listed_holders::{ListedHolders, RegisteredIdentifiers},
            reading::source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
        },
        ordering::ordering_direction::OrderingDirection,
    };
    use andromeda_postgresql_query::q_predicate::linked_target::TargetPage;
    use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::{PostgresQueryBuilder, SelectStatement};

    /// The Trips numbered `numbers`, `None` for none.
    fn trips(numbers: &[u8]) -> Option<SourceHeldTargets> {
        SourceHeldTargets::new(numbers.iter().map(|n| format!("urn:ngsi-ld:Trip:{n}").parse().expect("an identifier")))
    }

    /// Three linked entities assembled from their parts.
    fn assembled() -> Option<SourceHeldTargets> {
        trips(&[1, 2, 3])
    }

    /// `query` with each hop of its `q` passing over the assembled entities, none of
    /// which holds.
    fn passing_over(query: CompiledEntityQuery) -> CompiledEntityQuery {
        passing_over_but(query, &[])
    }

    /// `query` with each hop of its `q` passing over the assembled entities, those
    /// `holding` numbers being named instead.
    fn passing_over_but(mut query: CompiledEntityQuery, holding: &[u8]) -> CompiledEntityQuery {
        let q = query.selection.q.as_ref().expect("a filter");
        let named = || trips(holding).map(|trips| NamedTargets::new(trips, TargetHolders::StoreAndSources));
        query.selection.q = Some(q.reaching(&|_, _| JudgedTargets {
            assembled: assembled(),
            holding: named().into_iter().collect(),
        }));
        query
    }

    fn passes_over(statement: &SelectStatement) -> bool {
        statement.to_string(PostgresQueryBuilder).contains("<> ALL")
    }

    /// The filters whose hops an index answers, and those no index does: a chain, a
    /// complement, a hop beside another term, and two hops of one entity. An equality is
    /// counted with its values whatever the hops pass over, and an ordering is not.
    const HOPS: [&str; 7] = [
        "hasTrip{temperature}==3",
        "hasTrip{status{temperature}}==3",
        "hasTrip{temperature}!=3",
        "hasTrip{temperature}==3|status==1",
        "hasTrip{temperature}==3|status{temperature}==3",
        "hasTrip{status{temperature}}>3",
        "hasTrip{temperature}>3|status>1",
    ];

    /// PostgreSQL looks an identifier up by a hash only in an array the plan holds. The
    /// page, the identifiers alone and the total each pass over the entities, whether or
    /// not one of these holds.
    #[test]
    fn a_page_passing_over_linked_entities_is_planned_with_their_identifiers() {
        for (q, holding) in HOPS.into_iter().flat_map(|q| [(q, &[][..]), (q, &[2])]) {
            let query = passing_over_but(filtered(sensors(), q), holding);
            let page = built(&query, &past_first_sensor(), CountPolicy::Emit);
            assert!(passes_over(&page.select), "{q}");
            pretty_assertions::assert_eq!(page.planning.settings()[0].value, "force_custom_plan", "the page of {q}");
            let EntityTotal::Counted(total) = page.total else {
                panic!("past a cursor the total is a count of its own");
            };
            assert!(passes_over(&total.count), "{q}");
            pretty_assertions::assert_eq!(page.total_planning.settings()[0].value, "force_custom_plan", "the total of {q}");
            let ids = build_ids_query(&ContextTarget::Live, &query, &first_page(), &names()).expect("a valid statement");
            assert!(passes_over(&ids.select), "{q}");
            pretty_assertions::assert_eq!(ids.planning, StatementPlanning::BoundValues, "the identifiers of {q}");
        }
    }

    /// The same statements over whole entities pass over none.
    #[test]
    fn a_page_passing_over_no_linked_entity_keeps_its_planning() {
        let (cached, by_value, once) = (StatementPlanning::Cached, StatementPlanning::BoundValues, StatementPlanning::GenericSerial);
        let planned = HOPS.map(|q| {
            let query = filtered(sensors(), q);
            let page = built(&query, &past_first_sensor(), CountPolicy::Emit);
            let ids = build_ids_query(&ContextTarget::Live, &query, &first_page(), &names()).expect("a valid statement");
            (page.planning, page.total_planning, ids.planning)
        });
        pretty_assertions::assert_eq!(
            planned,
            [
                (once, by_value, cached),
                (cached, by_value, cached),
                (cached, by_value, cached),
                (cached, by_value, cached),
                (cached, by_value, cached),
                (cached, cached, cached),
                (cached, cached, cached),
            ]
        );
    }

    /// A merge of streams keeps running without parallel workers.
    #[test]
    fn a_walk_of_several_types_is_planned_with_the_identifiers_and_runs_serially() {
        let query = filtered(sensors_and_gateways(), HOPS[2]);
        for (query, planning) in [
            (passing_over(query.clone()), StatementPlanning::GatedBranches),
            (query, StatementPlanning::BoundedStreams),
        ] {
            pretty_assertions::assert_eq!(built(&query, &first_page(), CountPolicy::Omit).planning, planning);
            let ids = build_ids_query(&ContextTarget::Live, &query, &first_page(), &names()).expect("a valid statement");
            pretty_assertions::assert_eq!(ids.planning, planning);
        }
    }

    /// The other shapes a page takes over the same filter: walked in the order of a
    /// value index, and cut to the nearest matches, whose read tests the filter too.
    #[test]
    fn every_shape_of_a_page_is_planned_with_the_identifiers() {
        let mut ordered = filtered(sensors(), HOPS[2]);
        ordered.ordering.terms = vec![ordering_term(own_value("https://example.com/temperature"), OrderingDirection::Asc)];
        let page = built(&passing_over(ordered), &first_page(), CountPolicy::Omit);
        assert!(passes_over(&page.select));
        pretty_assertions::assert_eq!(page.planning.settings()[0].value, "force_custom_plan");

        let nearest = by_distance(filtered(sensors(), HOPS[2]), OrderingDirection::DistAsc);
        for (query, planning) in [
            (passing_over(nearest.clone()), StatementPlanning::GatedBranches),
            (nearest, StatementPlanning::GenericSerial),
        ] {
            let read = horizon_read(&ContextTarget::Live, &query, &first_page(), CountPolicy::Omit, &names());
            let read = read.expect("a valid statement").expect("a page ordered by distance");
            pretty_assertions::assert_eq!(read.planning, planning);
        }
    }

    /// The entities a chain of Relationships names are listed past those assembled at
    /// the hop before, and by their identifiers where their type is left out.
    #[test]
    fn a_listing_that_compares_identifiers_is_planned_with_them() {
        let query = filtered(sensors(), HOPS[1]);
        let (assembled, none) = (assembled(), RegisteredIdentifiers::default());
        let named = RegisteredIdentifiers {
            ids: vec!["urn:ngsi-ld:Trip:7".parse().expect("an identifier")],
            patterns: Vec::new(),
        };
        let planned = |holders: ListedHolders<'_>, uncovered: &[i32]| {
            let page = TargetPage {
                holders,
                uncovered,
                unsupplemented: uncovered,
                from: None,
                at_most: 11,
            };
            let chain = [14, 15].map(AttributeNameKey::from);
            let listing = build_linked_targets(&ContextTarget::Live, &query, &chain, page, &names()).expect("a valid statement");
            listing.expect("a chain of two").planning
        };
        let planning = |passed_over: &[Option<&SourceHeldTargets>], registered: &RegisteredIdentifiers, uncovered: &[i32]| {
            let holders = ListedHolders::EveryHolder {
                passed_over,
                registered,
                supplemented: &none,
            };
            planned(holders, uncovered)
        };
        let identified = ListedHolders::Identified {
            passed_over: &[None],
            ids: &named.ids,
        };
        pretty_assertions::assert_eq!(planned(identified, &[]), StatementPlanning::BoundValues);
        pretty_assertions::assert_eq!(planning(&[assembled.as_ref()], &none, &[]), StatementPlanning::BoundValues);
        pretty_assertions::assert_eq!(planning(&[None], &named, &[3]), StatementPlanning::BoundValues);
        pretty_assertions::assert_eq!(planning(&[None], &named, &[]), StatementPlanning::Cached);
        pretty_assertions::assert_eq!(planning(&[None], &none, &[3]), StatementPlanning::Cached);
    }
}
