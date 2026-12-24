//! The query a periodic (`timeInterval`) notification reads its candidates
//! with (clause 5.8.6).
//!
//! When the interval is reached, clause 5.8.6 sends "all the subscribed
//! Entities that match the query, geoquery and Scope query conditions". The
//! entity selectors, the `q`, the `geoQ`, the `scopeQ`, and the `pick` and
//! `omit` with the `datasetId`s are the members a Query Entities request
//! carries, so the store reads the candidates through the same query engine,
//! and only the Entities it would answer are read at all. The evaluation in
//! memory decides them again, at the same instant.

use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    standing_instant::StandingInstant,
};
use andromeda_subscription::{compiled::CompiledSubscription, entity_filter_set::EntityFilterSet};
use chrono::{DateTime, Utc};

/// The query reading the Entities `sub` notifies of as they stand at `at`:
/// its selectors as a union (clause 5.2.33) under its `q`, `geoQ` and
/// `scopeQ`, every Entity when it names none of them, less those its `pick`
/// and `omit` leave no member of, and `None` when a stored `geoQ` that no
/// longer compiles admits no Entity.
pub(crate) fn interval_query(sub: &CompiledSubscription, at: DateTime<Utc>) -> Option<CompiledEntityQuery> {
    let filters = match sub.entity_filters() {
        EntityFilterSet::AdmitsNothing => return None,
        EntityFilterSet::Evaluate(filters) => filters,
    };
    // clone: the query owns its filters, and the subscription keeps its own for the evaluation in memory
    let selection = EntitySelection::builder()
        // clone: the query owns its selectors, and the subscription lends its own
        .selectors(sub.selectors.iter().cloned().map(EntityConstraint::from).collect())
        .q(filters.q.cloned())
        .geo(filters.geo.cloned())
        .scope_q(filters.scope.cloned())
        .projected_members(sub.notified_members.projected.clone())
        .member_datasets(sub.notified_members.datasets.clone())
        .standing(StandingInstant::At(at))
        .build();
    Some(CompiledEntityQuery::builder().selection(selection).build())
}

#[cfg(test)]
mod tests {
    use crate::{
        interval_query::interval_query,
        periodic_fixture::{VEHICLE, periodic, stored_projection, tick},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetFilter,
        entity::compiled::CompiledEntityQuery,
        name_stage::Expanded,
        projection::projected_members::{ProjectedMembers, ScopeRetention},
        standing_instant::StandingInstant,
        type_selection::TypeSelection,
    };
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    fn query_of(members: &Value) -> CompiledEntityQuery {
        interval_query(&periodic(members), tick()).expect("the subscription admits entities")
    }

    /// The selectors of the query, as the identifiers and the type each
    /// names.
    fn selected(query: &CompiledEntityQuery) -> Vec<(Vec<Identifier>, Option<TypeSelection<Expanded>>)> {
        query
            .selection
            .selectors
            .iter()
            .map(|selector| (selector.ids.clone(), selector.type_selection.clone()))
            .collect()
    }

    fn vehicle_type() -> TypeSelection<Expanded> {
        TypeSelection::single(IriBuf::new(VEHICLE.to_owned()).expect("valid IRI").into())
    }

    /// Clause 5.2.33: the selectors are a union, each read as written, so an
    /// Entity two of them select is one candidate of the one query.
    #[test]
    fn two_selectors_are_read_as_one_union() {
        let query = query_of(&json!({"entities": [{"type": VEHICLE, "id": "urn:ngsi-ld:Vehicle:2"}, {"type": VEHICLE}]}));
        assert_eq!(
            selected(&query),
            vec![
                (vec!["urn:ngsi-ld:Vehicle:2".parse().expect("valid URI")], Some(vehicle_type())),
                (Vec::new(), Some(vehicle_type())),
            ]
        );
    }

    /// Clause 5.8.6: a stored `geoQ` that no longer compiles is still a
    /// defined geoquery, so no Entity is read rather than every one.
    #[test]
    fn a_geo_q_that_no_longer_compiles_reads_no_candidate() {
        let unusable = periodic(&json!({
            "entities": [{"type": VEHICLE}],
            "geoQ": {"georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": "[1, "}
        }));
        assert!(interval_query(&unusable, tick()).is_none());
    }

    /// Clause 5.8.6: "If none of query, geoquery and Scope query are defined,
    /// then all subscribed Entities shall be included", so the selectors alone
    /// decide, and nothing narrows what each Entity carries.
    #[test]
    fn a_subscription_without_filters_reads_its_selectors_alone() {
        let query = query_of(&json!({"entities": [{"type": VEHICLE}]}));
        assert_eq!(selected(&query), vec![(Vec::new(), Some(vehicle_type()))]);
        assert_eq!(
            (
                query.selection.q.is_none(),
                query.selection.geo.is_none(),
                query.selection.scope_q.is_none(),
                query.selection.attrs.is_empty(),
                query.selection.projected_members,
                query.selection.standing,
            ),
            (true, true, true, true, ProjectedMembers::Unconditional, StandingInstant::At(tick()))
        );
    }

    /// The query reads the Entities every filter keeps, judged at the tick's
    /// one instant.
    #[test]
    fn the_filters_are_read_with_the_selectors_at_the_tick_instant() {
        let query = query_of(&json!({
            "entities": [{"type": VEHICLE}],
            "q": "\"https://example.org/speed\">10",
            "geoQ": {"georel": "near;maxDistance==2000", "geometry": "Point", "coordinates": "[8.68, 49.40]"},
            "scopeQ": "/Spain"
        }));
        assert_eq!(
            (
                query.selection.q.is_some(),
                query.selection.geo.is_some(),
                query.selection.scope_q.is_some(),
                query.selection.standing,
            ),
            (true, true, true, StandingInstant::At(tick()))
        );
    }

    /// Clause 5.8.6: the Entities a `pick` leaves no member of are not notified,
    /// so the query leaves them out as a Query Entities with that `pick` and
    /// `datasetId` does, and a `datasetId` alone narrows no selection.
    #[test]
    fn a_pick_is_read_with_the_datasets_its_members_are_in() {
        let speed = "https://example.org/speed";
        let endpoint = json!({"uri": "http://subscriber.example.org/notify"});
        let picking = query_of(&json!({
            "entities": [{"type": VEHICLE}],
            "datasetId": ["@none"],
            "notification": {"pick": stored_projection(&[speed]), "endpoint": endpoint}
        }));
        assert_eq!(
            (picking.selection.projected_members, picking.selection.member_datasets),
            (
                ProjectedMembers::AnyOf {
                    attributes: vec![IriBuf::new(speed.to_owned()).expect("valid IRI")],
                    scope: ScopeRetention::Removed,
                },
                DatasetFilter::DefaultOnly
            )
        );
        let whole = query_of(&json!({"entities": [{"type": VEHICLE}], "datasetId": ["@none"]}));
        assert_eq!(
            (whole.selection.projected_members, whole.selection.member_datasets),
            (ProjectedMembers::Unconditional, DatasetFilter::Unfiltered)
        );
    }
}
