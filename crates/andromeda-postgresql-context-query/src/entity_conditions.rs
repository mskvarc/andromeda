//! The filters of an entity query, split by what each does to the Entities a
//! statement reads: the selection, tests of the Entity's own rows an index can
//! narrow the read by, and what each Entity read is tested by, of which a
//! statement takes as much of `q` and the geo-query as it answers by no other
//! means.

use crate::{
    carried_names::{attrs_condition, projected_member_condition},
    entity_relations::RowSource,
    selector_predicate::condition as selector_condition,
};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    entity_selection::ConsideredEntities,
    filter::reading::term_reading::TermReading,
    geo::compiled_geo_query::CompiledGeoQuery,
    scope::scope_query::ScopeQuery,
};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_predicate as geo_sql,
    geo_reference::ReferenceReading,
    ordering::horizon_envelope::HorizonEnvelope,
    q_predicate::{instance_scan::InstanceScan, projection as q_filter, value_object_guard::ValueObjectGuard},
    query_names::QueryNames,
    scope_predicate::{ScopeTarget, condition as scope_condition},
    selected_types::SelectedTypes,
};
use andromeda_postgresql_schema::current::EntitySearch;
use andromeda_postgresql_seaquery::literal::false_literal;
use sea_query::{Condition, IntoIden};

/// How much of a query's `q` a statement filters on.
#[derive(Debug, Clone, Copy)]
pub(crate) enum QFilter<'q> {
    /// The whole expression.
    Whole,
    /// The expression without one term of its top-level conjunction, which
    /// the statement answers by other means.
    Except(&'q TermReading),
    /// The whole expression, the own values of the Attributes the guard
    /// covers read without the readings of `value_object` their level
    /// covers, exact only while no current instance of them holds what the
    /// probe of their level asks for, which a statement tests beside it.
    Guarded(&'q ValueObjectGuard),
    /// None of it: the statement's rows are filtered by `q` further out.
    Omitted,
}

/// Whether a statement filters by the query's geo-query.
#[derive(Debug, Clone, Copy)]
pub(crate) enum GeoFilter<'h> {
    /// The selection is narrowed to the Entities the geo-query matches. On
    /// the default `location` that is a semi-join over the box hits of the
    /// selection's types, judged by the relation; on any other `GeoProperty`
    /// a correlated `EXISTS` over the Entity's instances.
    Matched,
    /// As [`GeoFilter::Matched`], for a statement that narrows its Entities
    /// to those whose hoisted default `location` box meets this envelope of a
    /// horizon: the semi-join reads its hoisted default instances within the
    /// envelope alone and keeps those measured within the horizon, which
    /// drops no Entity the statement returns.
    MatchedWithin(HorizonEnvelope<'h>),
    /// Each Entity the statement reads is tested for the geo-query by its
    /// key, for a statement that looks its Entities up one by one, where the
    /// set of every match would be read whole however few they are.
    Probed,
    /// The geo-query is left out, since each Entity the statement yields is
    /// probed for it further out.
    Omitted,
}

/// A query's filters, split by what each does to the Entities a statement
/// reads.
#[derive(Debug, Clone, Default)]
pub(crate) struct EntityConditions {
    /// Which Entities are read: the considered set and the selectors, tests
    /// of the Entity's own rows an index can narrow the read by.
    pub(crate) selection: Vec<Condition>,
    /// What each Entity read is tested by: `attrs`, the projected members,
    /// `q` and the geo-query as the statement asks, and `scopeQ`.
    pub(crate) tested: Vec<Condition>,
}

impl EntityConditions {
    /// Whether any of these filters narrows what the driving relation yields.
    pub(crate) const fn filtering(&self) -> Filtering {
        if self.selection.is_empty() && self.tested.is_empty() {
            Filtering::Unfiltered
        } else {
            Filtering::Filtered
        }
    }

    /// Every filter in one condition, the selection's first.
    pub(crate) fn whole(self) -> Condition {
        all_of(self.selection.into_iter().chain(self.tested))
    }
}

/// Whether a statement's filters narrow the rows its driving relation yields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filtering {
    /// No filter: every row the driving relation yields matches, as every
    /// member of a type selection's walk does when nothing else is asked.
    Unfiltered,
    /// A selector or a filter tests the rows the driving relation yields.
    Filtered,
}

/// Every condition of `conditions`, each a term of one conjunction.
pub(crate) fn all_of(conditions: impl IntoIterator<Item = Condition>) -> Condition {
    conditions.into_iter().fold(Condition::all(), Condition::add)
}

/// Builds sea-query `Condition` from compiled entity query filters.
///
/// The branch a statement runs against is chosen by the schema its relations
/// are qualified with, not by a predicate, so no branch term appears here; the
/// `rows` carry that schema to any subquery a filter opens, and `source` is
/// the relation the statement is driven by, which decides what of the
/// selectors is left to filter. The geo-query's reference is read as
/// `reading` says, which the statement's planning decides.
pub(crate) fn build_entity_conditions(
    query: &CompiledEntityQuery,
    names: &QueryNames,
    rows: &EntityRowRefs,
    source: &RowSource,
    q: QFilter<'_>,
    geo: GeoFilter<'_>,
    reading: ReferenceReading,
) -> Result<Condition, RenderError> {
    Ok(entity_conditions(query, names, rows, source, q, geo, reading)?.whole())
}

/// The filters of [`build_entity_conditions`], split into the selection and
/// what each Entity it reads is tested by.
pub(crate) fn entity_conditions(
    query: &CompiledEntityQuery,
    names: &QueryNames,
    rows: &EntityRowRefs,
    source: &RowSource,
    q: QFilter<'_>,
    geo: GeoFilter<'_>,
    reading: ReferenceReading,
) -> Result<EntityConditions, RenderError> {
    Ok(EntityConditions {
        selection: selection_conditions(query, names, rows, source),
        tested: tested_conditions(query, names, rows, q, geo, reading)?,
    })
}

/// Which Entities a statement driven by `source` reads: the considered set
/// and the selectors.
pub(crate) fn selection_conditions(query: &CompiledEntityQuery, names: &QueryNames, rows: &EntityRowRefs, source: &RowSource) -> Vec<Condition> {
    let mut selection = Vec::new();

    // Clause 5.5.14: a request narrowed to an empty identifier set considers no
    // entity, so nothing can match it whatever the selectors and filters admit.
    // Rendered as a constant `FALSE` rather than as an empty
    // `id = ANY(ARRAY[]::text[])`: the two match the same nothing, and the
    // constant is the one PostgreSQL folds into a one-time filter that reads no
    // row at all.
    match query.selection.considered {
        ConsideredEntities::Selected => {}
        ConsideredEntities::NoEntity => selection.push(false_literal().into()),
    }

    if let Some(selectors) = selector_condition(&query.selection, rows, &names.types, source) {
        selection.push(selectors);
    }
    selection
}

/// What each Entity a statement reads through `rows` is tested by: `attrs`,
/// the projected members, `q` and the geo-query as `q` and `geo` say, its
/// reference read as `reading` says, and `scopeQ`, the last read off the
/// search row named `entity_search`.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn tested_conditions(
    query: &CompiledEntityQuery,
    names: &QueryNames,
    rows: &EntityRowRefs,
    q: QFilter<'_>,
    geo: GeoFilter<'_>,
    reading: ReferenceReading,
) -> Result<Vec<Condition>, RenderError> {
    let mut tested = Vec::new();

    if let Some(attrs) = attrs_condition(&query.selection, names, rows) {
        tested.push(attrs);
    }

    // Clauses 5.7.2.5 and 6.3.13: an entity the `pick` / `omit` projection
    // would reduce to no member is not selected, so it is left out here, where
    // the count and the page are taken.
    if let Some(members) = projected_member_condition(&query.selection.projected_members, names, rows) {
        tested.push(members);
    }

    if let Some(compiled) = &query.selection.q {
        let scan = InstanceScan::Current(rows);
        match q {
            QFilter::Whole => tested.push(q_filter::compile(compiled.reading(), &scan, names)),
            QFilter::Except(answered) => tested.push(q_filter::compile_except(compiled.reading(), answered, &scan, names)),
            QFilter::Guarded(guard) => tested.push(q_filter::compile_guarded(compiled.reading(), &scan, names, guard)),
            QFilter::Omitted => {}
        }
    }

    if let Some(geo_query) = &query.selection.geo {
        match geo {
            GeoFilter::Matched => tested.push(matched(query, names, geo_query, rows, reading, None)?),
            GeoFilter::MatchedWithin(envelope) => tested.push(matched(query, names, geo_query, rows, reading, Some(envelope))?),
            GeoFilter::Probed => tested.push(geo_sql::probe(geo_query, rows, &names.attributes, reading)?),
            GeoFilter::Omitted => {}
        }
    }

    if let Some(scope_q) = &query.selection.scope_q {
        tested.push(scope_paths_condition(scope_q, EntitySearch::Table));
    }

    Ok(tested)
}

/// The Entities `rows` names that `geo`, the geo-query of `query`, matches,
/// its reference read as `reading` says, the hoisted default instances read
/// within the envelope `within` when the statement narrows to a horizon.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
fn matched(
    query: &CompiledEntityQuery,
    names: &QueryNames,
    geo: &CompiledGeoQuery,
    rows: &EntityRowRefs,
    reading: ReferenceReading,
    within: Option<HorizonEnvelope<'_>>,
) -> Result<Condition, RenderError> {
    geo_sql::condition(
        geo,
        rows,
        &query.selection.default_location,
        &names.attributes,
        SelectedTypes::of(&query.selection, &names.types).as_ref(),
        reading,
        within,
    )
}

/// `scope_q` (clause 4.19) tested on the scope paths of the search row the
/// statement names `search`.
pub(crate) fn scope_paths_condition(scope_q: &ScopeQuery, search: impl IntoIden) -> Condition {
    scope_condition(scope_q, &ScopeTarget::paths((search, EntitySearch::ScopePaths)))
}
