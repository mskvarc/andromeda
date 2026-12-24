//! Stage 2 of a temporal query: the attribute history of every entity of a
//! page, optionally narrowed to one clause 6.3.10 page of instances per
//! attribute, read in one statement.
//!
//! The statement reads the attribute source of the branch, which reaches the
//! hypertable through the temporal catalogue alone, so an entity whose
//! current state was deleted (clause 5.6.6) still answers with its evolution,
//! and on the live branch carries the entries still queued for it. Every row
//! carries its own `attribute_kind` and `value_kind`, which is what the
//! reconstruction reads: a historical instance's kind is a fact of the row,
//! never re-derived from a catalogue that a later type change would have
//! overwritten.

use crate::{
    aggregation::{build_aggregation_query, in_listing_order},
    alias::{Ah, An},
    entity_reads::{each_entity, in_page_order},
    represented_filters::met_restrictions,
    returned_instances::returned_instances,
    stream_bound::StreamBound,
    stream_page::{StreamPaging, in_rendering_order, last_n_history, project_whole_streams, walked_history},
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_query::{dataset_selector::DatasetFilter, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_query::{
    dataset_predicate::dataset_condition,
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{
        HistoryBranch,
        HistoryOf,
        attribute_rows::attribute_rows,
        axis::{axis_column, axis_present, axis_window},
    },
    query_names::QueryNames,
};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::{pg_array::is_any_of, postgis::st_as_ewkb, unnest::UnnestAliased};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use iri_rs::IriBuf;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement};

/// Alias `entity_rows`: the rows the read of one Entity answers.
#[derive(Iden, Clone, Copy)]
#[iden = "entity_rows"]
struct EntityRows;

/// Build Stage 2: the temporal history of each of `entity_ids`, every row
/// beside the identifier of its Entity, ordered by it and then in the order
/// the representation reads the rows of one Entity, a page with a direction
/// keeping each stream as `bound` says.
///
/// Every Entity is read on its own inside one statement
/// ([`each_entity`]), so a page of entities costs one round trip and one
/// planning, and each Entity's streams are still read through their own
/// indexes.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn build_temporal_history_query(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    bound: StreamBound,
) -> Result<UnnestAliased<SelectStatement>, RenderError> {
    // The ranked, unranked and aggregated shapes read the same entity's rows
    // among the same represented instances, so none can reach a row the others
    // cannot.
    let condition = returned_instances(branch, compiled, names)?;
    Ok(match compiled.representation.format {
        // The grouped extension format runs the same aggregation pipeline; the
        // builder adds the group-key columns when `representation.grouping` is set.
        TemporalFormat::AggregatedValues | TemporalFormat::GroupedValues => aggregated_history(branch, entity_ids, compiled, &condition, names),
        TemporalFormat::Normalized | TemporalFormat::TemporalValues => {
            let mut select = each_entity(entity_ids, EntityRows, |of| build_history_query(branch, of, compiled, condition, bound));
            in_rendering_order(&mut select, EntityRows, axis_column(compiled.window.timeproperty));
            every_entity_row(select)
        }
    })
}

/// The aggregates `compiled` asks for of the instances `condition` admits of
/// each of `entity_ids`, every row beside the identifier of its Entity.
pub(crate) fn aggregated_history(
    branch: &HistoryBranch,
    entity_ids: &[Identifier],
    compiled: &CompiledTemporalQuery,
    condition: &Condition,
    names: &QueryNames,
) -> UnnestAliased<SelectStatement> {
    let mut select = each_entity(entity_ids, EntityRows, |of| build_aggregation_query(branch, of, compiled, condition, names));
    in_listing_order(&mut select, EntityRows);
    every_entity_row(select)
}

/// `select`, projecting every column read of each Entity, its Entities in the
/// order of the page.
fn every_entity_row(mut select: SelectStatement) -> UnnestAliased<SelectStatement> {
    select.expr(Expr::col((EntityRows, Asterisk)));
    in_page_order(select)
}

/// The Attribute instances the temporal representation of an entity carries,
/// over the rows of [`base_history_source`], before its projection reduces it:
/// stage 2 reads those of the Attributes the projection keeps, and stage 1 asks
/// whether it leaves an entity any of them.
///
/// Clause 5.2.21: an instance is placed on the requested axis by the column that
/// holds it, and an instance that holds no instant there is represented by no
/// read on that axis. Clause 4.5.7 places every instance of the representation
/// "at a particular point in time, which is recorded as a Temporal Property of
/// the instance"; clause 6.3.10 pages it by that instant and clause 4.5.9 pairs
/// each value with it. Such an instance stays readable on `createdAt` and
/// `modifiedAt`, which the broker stamps on every instance (clause 4.8).
/// `deletedAt` exists only on a row that records a deletion, so asking for that
/// axis asks for those rows and no others; the deletion is recognised by the
/// axis itself rather than by a sentinel value.
///
/// The rows are the history of the Evolution `of` names, read under [`Ah`],
/// which `q` and the geo-query narrow as [`met_restrictions`] says, the
/// geo-query's reference read as `reading` says.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub(crate) fn represented_instances(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    reading: ReferenceReading,
) -> Result<Condition, RenderError> {
    // The last step of clause 5.7.4.4 keeps the instances that meet "the
    // temporal, query and geoquery restrictions"; a Scope query selects
    // Entities only (clauses 4.19 and 5.7.4.4 step S4), so it narrows nothing.
    Ok(concerned_instances(compiled, names).add_option(met_restrictions(branch, of, compiled, names, reading)?))
}

/// The rows under [`Ah`] placed in the window, of the Attributes and the
/// datasets `compiled` names, before `q` and the geo-query narrow them.
pub(crate) fn concerned_instances(compiled: &CompiledTemporalQuery, names: &QueryNames) -> Condition {
    // Clause 5.7.4.4 step S8 (5.7.3.4 for a retrieval): the `datasetId`
    // parameter keeps only the instances of the datasets it names. It filters
    // the instances an Entity is represented with, never which Entities are.
    instances_of_every_dataset(compiled, names).add(of_named_datasets(compiled))
}

/// The rows under [`Ah`] of the datasets `compiled` names, or of any when it names
/// none.
pub(crate) fn of_named_datasets(compiled: &CompiledTemporalQuery) -> Condition {
    dataset_condition(
        &Expr::col((Ah, HistoryGrain::DatasetKey)),
        &DatasetFilter::from_selectors(&compiled.instances.dataset_id_filter),
    )
}

/// The rows under [`Ah`] placed in the window, of the Attributes `compiled`
/// names.
pub(crate) fn instances_of_every_dataset(compiled: &CompiledTemporalQuery, names: &QueryNames) -> Condition {
    let timeproperty = compiled.window.timeproperty;
    let condition = Condition::all()
        .add(axis_present(Ah, timeproperty))
        .add(axis_window(Ah, timeproperty, &compiled.window.interval));
    // The `attrs` selection narrows by the dictionary keys its names resolved
    // to, on the source's own grain column.
    if compiled.instances.attr_filter.is_empty() {
        return condition;
    }
    let keys = names.attributes.keys_of(compiled.instances.attr_filter.iter().map(IriBuf::as_str));
    condition.add(is_any_of(
        Expr::col((Ah, HistoryGrain::AttributeNameKey)),
        keys.into_iter().map(AttributeNameKey::get),
    ))
}

/// The attribute rows `of` reads beside the name of their attribute, shared by
/// the ranked and unranked shapes and the aggregation so none can reach a row
/// the others cannot.
pub(crate) fn base_history_source(select: &mut SelectStatement, branch: &HistoryBranch, of: &HistoryOf) {
    select.from(attribute_rows(branch, of, Ah));
    join_attribute_names(select);
}

/// Join the name of the attribute every row read under [`Ah`] keys, which
/// [`project_base_columns`] projects.
pub(crate) fn join_attribute_names(select: &mut SelectStatement) {
    select.join_as(
        JoinType::Join,
        AttributeNames::Table,
        An,
        Expr::col((An, AttributeNames::AttributeNameKey)).equals((Ah, HistoryGrain::AttributeNameKey)),
    );
}

/// Project every column a history row carries.
///
/// The two instance-identity columns are projected side by side: an identifier
/// in the form the broker mints is a `UUID` rendered through the permanent URN
/// template, any other (clause 4.5.7 requires a client's to survive) is the
/// stored text, and exactly one of them is populated on every row.
pub(crate) fn project_base_columns(select: &mut SelectStatement) {
    for column in [
        AttributeHistory::RecordedAt,
        AttributeHistory::AttributeKind,
        AttributeHistory::ValueKind,
        AttributeHistory::ObservedAt,
        AttributeHistory::CreatedAt,
        AttributeHistory::ModifiedAt,
        AttributeHistory::DeletedAt,
        AttributeHistory::GeneratedInstanceId,
        AttributeHistory::VerbatimInstanceId,
        AttributeHistory::ValueNumber,
        AttributeHistory::ValueString,
        AttributeHistory::ValueLanguage,
        AttributeHistory::ValueBoolean,
        AttributeHistory::ValueGeometryMembers,
        AttributeHistory::ValueObject,
        AttributeHistory::ValueDateTime,
        AttributeHistory::ValueUri,
        AttributeHistory::UnitCodeId,
        AttributeHistory::ValueTypeKey,
        AttributeHistory::ValueDatatypeKey,
        AttributeHistory::ObjectTypeKeys,
        AttributeHistory::ExpiresAt,
        AttributeHistory::SubAttributes,
        AttributeHistory::WriteId,
        AttributeHistory::WriteOrdinal,
    ] {
        select.expr(Expr::col((Ah, column)));
    }
    // The geometry is serialised back to EWKB in the statement; the store
    // decodes that wire form into a GeoJSON value in Rust.
    select.expr_as(st_as_ewkb(Expr::col((Ah, AttributeHistory::ValueGeometry))), Alias::new("value_geometry_ewkb"));
    select.expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"));
    select.expr(Expr::col((Ah, HistoryGrain::DatasetKey)));
}

/// Build the history query, narrowed to the page the query compiled, each
/// stream of a page with a direction kept as `bound` says.
fn build_history_query(branch: &HistoryBranch, of: &HistoryOf, compiled: &CompiledTemporalQuery, condition: Condition, bound: StreamBound) -> SelectStatement {
    match StreamPaging::of(compiled.instances.page) {
        StreamPaging::Whole => history_rows(branch, of, condition),
        StreamPaging::LastN(n) => last_n_history(branch, of, compiled, &condition, n),
        StreamPaging::Walked(walk, size) => walked_history(branch, of, compiled, &condition, (walk, size), bound),
    }
}

/// The history rows of the Evolution `of` names that `condition` admits under
/// [`Ah`], with every column an instance is read back from.
#[must_use]
pub fn history_rows(branch: &HistoryBranch, of: &HistoryOf, condition: Condition) -> SelectStatement {
    let mut select = Query::select();
    project_base_columns(&mut select);
    project_whole_streams(&mut select);
    base_history_source(&mut select, branch, of);
    select.cond_where(condition);
    select.take()
}

#[cfg(test)]
mod tests {
    use crate::{history::build_temporal_history_query, stream_bound::StreamBound};
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, positive_distance::PositiveDistance, written_geometry::WrittenGeometry};
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        entity_selection::EntitySelection,
        geo::compiled_geo_query::CompiledGeoQuery,
        scope::scope_query::ScopeQuery,
        temporal::{
            aggregation_period::AggregationPeriod,
            compiled::CompiledTemporalQuery,
            instance_page::InstancePage,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_snapshot::statement_snapshot, unnest::UnnestAliased};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use sea_query::{Alias, IntoIden, SelectStatement};
    use std::{num::NonZeroU32, slice, str::FromStr};

    /// The one entity these tests build a history statement for.
    fn vehicle_id() -> Identifier {
        "urn:ngsi-ld:Vehicle:1".parse().expect("valid entity id")
    }

    /// `n` as a client `lastN`.
    fn count(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).expect("a positive count")
    }

    /// A query with every filter absent, for tests that vary one part at a time.
    fn minimal_compiled() -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().build())
            .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).build())
            .instances(InstanceSelection::builder().build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::Normalized)
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    /// The stage-2 statement over the live branch for the one entity.
    fn statement_of(compiled: &CompiledTemporalQuery) -> UnnestAliased<SelectStatement> {
        build_temporal_history_query(
            &HistoryBranch::live(),
            slice::from_ref(&vehicle_id()),
            compiled,
            &QueryNames::default(),
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read")
    }

    #[test]
    fn build_temporal_history_no_filters() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-build-temporal-history-no-filters", statement);
    }

    /// Clause 5.6.6 leaves the evolution standing when the current entity is
    /// deleted, so stage 2 reaches the entity grain through the stream's
    /// identity row and not through the current-state tables.
    #[test]
    fn history_reaches_the_entity_through_the_temporal_catalogue() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-history-reaches-the-entity-through-the-temporal-catalogue", statement);
    }

    /// The kind of a historical instance is a fact of the row, because the
    /// catalogue records only the current kind of the stream and would
    /// reinterpret older rows through it.
    #[test]
    fn every_row_carries_its_own_attribute_and_value_kind() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-every-row-carries-its-own-attribute-and-value-kind", statement);
    }

    /// Clause 4.5.7: a client-supplied `instanceId` survives verbatim while a
    /// broker-minted one is a UUID rendered through the permanent template, so
    /// both columns are projected and the reconstruction picks the populated one.
    #[test]
    fn both_halves_of_the_instance_identity_are_projected() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-both-halves-of-the-instance-identity-are-projected", statement);
    }

    /// All four axes of clause 5.2.21 are rendered, and the operational
    /// `recorded_at` is projected for ordering only, never as a substitute for
    /// an axis the row does not carry: no axis is coalesced with another.
    #[test]
    fn all_four_time_axes_are_projected_without_substitution() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-all-four-time-axes-are-projected-without-substitution", statement);
    }

    /// Clause 5.2.21: the deletion axis exists only on the rows that record a
    /// deletion, and those are recognised by the axis rather than by a null URN
    /// stored in a value column.
    #[test]
    fn the_deleted_at_axis_selects_the_rows_that_carry_it() {
        let mut compiled = minimal_compiled();
        compiled.window.timeproperty = TimeProp::Deleted;
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-the-deleted-at-axis-selects-the-rows-that-carry-it", statement);
    }

    #[test]
    fn build_temporal_history_before() {
        let mut compiled = minimal_compiled();
        compiled.window.interval = TimeInterval::Before("2024-01-15T10:00:00Z".parse().expect("valid instant"));
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-build-temporal-history-before", statement);
    }

    #[test]
    fn build_temporal_history_after() {
        let mut compiled = minimal_compiled();
        compiled.window.interval = TimeInterval::After("2024-01-15T10:00:00Z".parse().expect("valid instant"));
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-build-temporal-history-after", statement);
    }

    #[test]
    fn build_temporal_history_between() {
        let mut compiled = minimal_compiled();
        compiled.window.interval = TimeInterval::Between {
            from: "2024-01-15T10:00:00Z".parse().expect("valid instant"),
            to: "2024-01-15T12:00:00Z".parse().expect("valid instant"),
        };
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-build-temporal-history-between", statement);
    }

    /// Clause 4.11 defaults the selector to `observedAt`; each axis is filtered
    /// on its own column, so an instance with no `observedAt` matches no
    /// `observedAt` window.
    #[test]
    fn each_time_property_filters_its_own_column() {
        let before_on = |prop: TimeProp| {
            let mut compiled = minimal_compiled();
            compiled.window.timeproperty = prop;
            compiled.window.interval = TimeInterval::Before("2024-01-15T10:00:00Z".parse().expect("valid instant"));
            statement_of(&compiled)
        };
        let observed = before_on(TimeProp::Observed);
        assert_statement_snapshot!("history-each-time-property-filters-its-own-column-1", observed);
        let created = before_on(TimeProp::Created);
        assert_statement_snapshot!("history-each-time-property-filters-its-own-column-2", created);
        let modified = before_on(TimeProp::Modified);
        assert_statement_snapshot!("history-each-time-property-filters-its-own-column-3", modified);
        let deleted = before_on(TimeProp::Deleted);
        assert_statement_snapshot!("history-each-time-property-filters-its-own-column-4", deleted);
    }

    #[test]
    fn build_temporal_history_with_attrs() {
        let mut compiled = minimal_compiled();
        compiled.instances.attr_filter = vec![IriBuf::new("https://uri.etsi.org/ngsi-ld/default-context/speed".to_string()).expect("valid IRI")];
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs([(
                "https://uri.etsi.org/ngsi-ld/default-context/speed".parse().expect("valid attribute name"),
                AttributeNameKey::from(7),
            )]),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        };
        let statement = build_temporal_history_query(
            &HistoryBranch::live_recorded(),
            slice::from_ref(&vehicle_id()),
            &compiled,
            &names,
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read");
        assert_statement_snapshot!("history-build-temporal-history-with-attrs", statement);
    }

    /// Clause 4.5.5: `@none` selects the instance that carries no `datasetId`,
    /// which the stream catalogue holds as a NULL column and its grain index
    /// keys as the empty string, so `@none` beside named datasets is one
    /// membership test.
    #[test]
    fn dataset_id_none_selects_the_default_instance() {
        let selectors = |raw: &[&str]| -> Vec<DatasetSelector> { raw.iter().map(|entry| entry.parse::<DatasetSelector>().expect("valid")).collect() };

        let mut compiled = minimal_compiled();
        compiled.instances.dataset_id_filter = selectors(&["@none"]);
        let none = statement_of(&compiled);
        assert_statement_snapshot!("history-dataset-id-none-selects-the-default-instance-1", none);

        let mut compiled = minimal_compiled();
        compiled.instances.dataset_id_filter = selectors(&["urn:ngsi-ld:Dataset:one"]);
        let one = statement_of(&compiled);
        assert_statement_snapshot!("history-dataset-id-none-selects-the-default-instance-2", one);

        let mut compiled = minimal_compiled();
        compiled.instances.dataset_id_filter = selectors(&["@none", "urn:ngsi-ld:Dataset:one"]);
        let both = statement_of(&compiled);
        assert_statement_snapshot!("history-dataset-id-none-selects-the-default-instance-3", both);
    }

    #[test]
    fn build_aggregation_query_with_period() {
        let mut compiled = minimal_compiled();
        compiled.representation.format = TemporalFormat::AggregatedValues;
        compiled.representation.aggr_methods = vec![AggrMethod::Avg, AggrMethod::Min, AggrMethod::Max];
        compiled.representation.aggr_period_duration = AggregationPeriod::of_parameter("PT1H").expect("valid period");
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-build-aggregation-query-with-period", statement);
    }

    #[test]
    fn build_aggregation_query_whole_range() {
        let mut compiled = minimal_compiled();
        compiled.representation.format = TemporalFormat::AggregatedValues;
        compiled.representation.aggr_methods = vec![AggrMethod::TotalCount];
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-build-aggregation-query-whole-range", statement);
    }

    /// Clause 5.7.4.4 keeps the instances that meet the temporal, query and
    /// geoquery restrictions, so a Scope query, which stage 1 applies to
    /// select the Entity, leaves the instances of the Entity whole on every
    /// axis.
    #[test]
    fn a_temporal_scope_q_leaves_the_instances_of_a_selected_entity_whole() {
        let scoped_on = |axis: TimeProp| {
            let mut scoped = minimal_compiled();
            scoped.window.timeproperty = axis;
            scoped.entities.scope_q = Some("/Madrid/#".parse::<ScopeQuery>().expect("valid scope query"));
            statement_of(&scoped)
        };
        let unscoped_on = |axis: TimeProp| {
            let mut unscoped = minimal_compiled();
            unscoped.window.timeproperty = axis;
            statement_of(&unscoped)
        };
        let observed = scoped_on(TimeProp::Observed);
        assert_eq!(statement_snapshot(&observed), statement_snapshot(&unscoped_on(TimeProp::Observed)));
        assert_statement_snapshot!("history-a-temporal-scope-q-leaves-the-instances-of-a-selected-entity-whole-1", observed);
        let modified = scoped_on(TimeProp::Modified);
        assert_eq!(statement_snapshot(&modified), statement_snapshot(&unscoped_on(TimeProp::Modified)));
        assert_statement_snapshot!("history-a-temporal-scope-q-leaves-the-instances-of-a-selected-entity-whole-2", modified);
    }

    /// Clause 5.7.3: the evolution of one entity on the live branch is its
    /// recorded rows and its queued entries, both read for that entity alone.
    #[test]
    fn the_history_read_unions_the_pending_rows_of_the_entity() {
        let live = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-the-history-read-unions-the-pending-rows-of-the-entity-1", live);
        let snapshot = Alias::new("snap_7").into_iden();
        let recorded = build_temporal_history_query(
            &HistoryBranch::recorded_in(snapshot),
            slice::from_ref(&vehicle_id()),
            &minimal_compiled(),
            &QueryNames::default(),
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read");
        assert_statement_snapshot!("history-the-history-read-unions-the-pending-rows-of-the-entity-2", recorded);
    }

    /// `between` 2024-01-15T10:00Z and 2024-01-16T10:00Z, the window the page
    /// tests read.
    fn one_day() -> TimeInterval {
        TimeInterval::Between {
            from: "2024-01-15T10:00:00Z".parse().expect("valid instant"),
            to: "2024-01-16T10:00:00Z".parse().expect("valid instant"),
        }
    }

    /// The stage 2 statement of `page` over `interval` on the recorded rows
    /// alone.
    fn recorded_statement_of(page: InstancePage, interval: TimeInterval) -> UnnestAliased<SelectStatement> {
        let mut compiled = minimal_compiled();
        compiled.instances.page = page;
        compiled.window.interval = interval;
        build_temporal_history_query(
            &HistoryBranch::live_recorded(),
            slice::from_ref(&vehicle_id()),
            &compiled,
            &QueryNames::default(),
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read")
    }

    /// Clauses 5.7.3.4 and 5.7.4.4: `lastN` is the last `n` instances of each
    /// stream, read most recent first through the axis index and limited, so
    /// the read stops after them instead of ranking the window.
    #[test]
    fn a_last_n_page_reads_each_stream_backwards_with_a_limit() {
        let statement = recorded_statement_of(InstancePage::LastN { n: count(5) }, one_day());
        assert_statement_snapshot!("history-a-last-n-page-reads-each-stream-backwards-with-a-limit", statement);
    }

    /// Clause 6.3.10 forwards: the page is read through the axis index from
    /// the least recent instant, its edge the `size`-th instance, so neither
    /// read goes past the page.
    #[test]
    fn a_forward_page_reads_each_stream_with_a_limit() {
        let statement = recorded_statement_of(InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-forward-page-reads-each-stream-with-a-limit", statement);
    }

    /// The kept instances stay a subquery behind `OFFSET 0`, so the planner
    /// finds a stream's edge once before reading the stream's rows, whatever
    /// it estimates the stream to hold, rather than once per row.
    #[test]
    fn a_page_reads_its_kept_instances_behind_a_fence_after_the_edge() {
        let forward = recorded_statement_of(InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-page-reads-its-kept-instances-behind-a-fence-after-the-edge-1", forward);
        let backward = recorded_statement_of(
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            one_day(),
        );
        assert_statement_snapshot!("history-a-page-reads-its-kept-instances-behind-a-fence-after-the-edge-2", backward);
    }

    /// The page keeps every instance up to its edge instant rather than a
    /// count of them, so the group sharing the instant at the edge stays on
    /// one page; the instances on the inclusive lower bound are the group the
    /// previous page ended on and do not count towards the edge.
    #[test]
    fn instances_sharing_an_instant_stay_on_one_page() {
        let bounded = recorded_statement_of(InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-instances-sharing-an-instant-stay-on-one-page-1", bounded);
        // An unbounded window has no lower bound to leave uncounted.
        let unbounded = recorded_statement_of(InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-instances-sharing-an-instant-stay-on-one-page-2", unbounded);
    }

    /// Clause 6.3.10 backwards: `before` is an exclusive bound, so the page
    /// counts every instance and keeps all those from its edge on.
    #[test]
    fn a_backward_page_keeps_every_instance_from_its_edge() {
        let statement = recorded_statement_of(
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            TimeInterval::Before("2024-01-15T10:00:00Z".parse().expect("valid instant")),
        );
        assert_statement_snapshot!("history-a-backward-page-keeps-every-instance-from-its-edge", statement);
    }

    /// A page reports whether each stream holds an instance beyond its edge,
    /// which is what the response's `Content-Range` is cut on.
    #[test]
    fn a_page_reports_whether_each_stream_runs_on_beyond_it() {
        let forward = recorded_statement_of(InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-page-reports-whether-each-stream-runs-on-beyond-it-1", forward);
        let backward = recorded_statement_of(
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            one_day(),
        );
        assert_statement_snapshot!("history-a-page-reports-whether-each-stream-runs-on-beyond-it-2", backward);
    }

    /// Clause 4.5.7 places every instance of a temporal representation "at a
    /// particular point in time, which is recorded as a Temporal Property of
    /// the instance", so a read on any axis, whatever its page, represents
    /// only the instances that carry an instant there, and none is read apart.
    #[test]
    fn every_read_on_an_axis_represents_only_the_instances_carrying_it() {
        let observed_whole = recorded_statement_on(TimeProp::Observed, InstancePage::Whole, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-1", observed_whole);
        let observed_forward = recorded_statement_on(TimeProp::Observed, InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-2", observed_forward);
        let observed_backward = recorded_statement_on(
            TimeProp::Observed,
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            TimeInterval::Unbounded,
        );
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-3", observed_backward);
        let observed_last_n = recorded_statement_on(TimeProp::Observed, InstancePage::LastN { n: count(3) }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-4", observed_last_n);
        let created_whole = recorded_statement_on(TimeProp::Created, InstancePage::Whole, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-5", created_whole);
        let created_forward = recorded_statement_on(TimeProp::Created, InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-6", created_forward);
        let created_backward = recorded_statement_on(
            TimeProp::Created,
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            TimeInterval::Unbounded,
        );
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-7", created_backward);
        let created_last_n = recorded_statement_on(TimeProp::Created, InstancePage::LastN { n: count(3) }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-8", created_last_n);
        let modified_whole = recorded_statement_on(TimeProp::Modified, InstancePage::Whole, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-9", modified_whole);
        let modified_forward = recorded_statement_on(TimeProp::Modified, InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-10", modified_forward);
        let modified_backward = recorded_statement_on(
            TimeProp::Modified,
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            TimeInterval::Unbounded,
        );
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-11", modified_backward);
        let modified_last_n = recorded_statement_on(TimeProp::Modified, InstancePage::LastN { n: count(3) }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-12", modified_last_n);
        let deleted_whole = recorded_statement_on(TimeProp::Deleted, InstancePage::Whole, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-13", deleted_whole);
        let deleted_forward = recorded_statement_on(TimeProp::Deleted, InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-14", deleted_forward);
        let deleted_backward = recorded_statement_on(
            TimeProp::Deleted,
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
            TimeInterval::Unbounded,
        );
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-15", deleted_backward);
        let deleted_last_n = recorded_statement_on(TimeProp::Deleted, InstancePage::LastN { n: count(3) }, TimeInterval::Unbounded);
        assert_statement_snapshot!("history-every-read-on-an-axis-represents-only-the-instances-carrying-it-16", deleted_last_n);
    }

    /// Clause 4.5.19 places every aggregate in a period of the time range, the
    /// whole-range period of an absent `aggrPeriodDuration` included, so an
    /// aggregation of every instance or of the last `n`, over a grid or the
    /// whole range, folds only instances that carry an instant on the axis.
    #[test]
    fn every_aggregation_folds_only_the_instances_carrying_the_axis() {
        let aggregated = |period: &str, page: InstancePage| {
            let mut compiled = minimal_compiled();
            compiled.representation.format = TemporalFormat::AggregatedValues;
            compiled.representation.aggr_methods = vec![AggrMethod::Sum];
            compiled.representation.aggr_period_duration = AggregationPeriod::of_parameter(period).expect("valid period");
            compiled.instances.page = page;
            build_temporal_history_query(
                &HistoryBranch::live_recorded(),
                slice::from_ref(&vehicle_id()),
                &compiled,
                &QueryNames::default(),
                StreamBound::OwnEdge,
            )
            .expect("a renderable history read")
        };
        let hour_whole = aggregated("PT1H", InstancePage::Whole);
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-1", hour_whole);
        let hour_forward = aggregated("PT1H", InstancePage::Forward { size: 100 });
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-2", hour_forward);
        let hour_backward = aggregated(
            "PT1H",
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
        );
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-3", hour_backward);
        let hour_last_n = aggregated("PT1H", InstancePage::LastN { n: count(3) });
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-4", hour_last_n);
        let range_whole = aggregated("PT0S", InstancePage::Whole);
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-5", range_whole);
        let range_forward = aggregated("PT0S", InstancePage::Forward { size: 100 });
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-6", range_forward);
        let range_backward = aggregated(
            "PT0S",
            InstancePage::Backward {
                size: 1000,
                requested: count(5000),
            },
        );
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-7", range_backward);
        let range_last_n = aggregated("PT0S", InstancePage::LastN { n: count(3) });
        assert_statement_snapshot!("history-every-aggregation-folds-only-the-instances-carrying-the-axis-8", range_last_n);
    }

    /// On the live branch a stream's recorded rows and its queued entries are
    /// each ordered and limited before they are joined, so the limit reaches
    /// the axis index.
    #[test]
    fn each_part_of_a_live_stream_is_ordered_and_limited_on_its_own() {
        let mut compiled = minimal_compiled();
        compiled.instances.page = InstancePage::LastN { n: count(5) };
        compiled.window.interval = one_day();
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("history-each-part-of-a-live-stream-is-ordered-and-limited-on-its-own", statement);
    }

    /// Every instance of a stream carries its attribute's name, so the name is
    /// joined once per stream rather than per instance read.
    #[test]
    fn a_page_joins_the_attribute_name_once_per_stream() {
        let statement = recorded_statement_of(InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-page-joins-the-attribute-name-once-per-stream", statement);
    }

    /// The stage 2 statement of `page` over `interval` on the axis `axis`, on
    /// the recorded rows alone.
    fn recorded_statement_on(axis: TimeProp, page: InstancePage, interval: TimeInterval) -> UnnestAliased<SelectStatement> {
        let mut compiled = minimal_compiled();
        compiled.window.timeproperty = axis;
        compiled.instances.page = page;
        compiled.window.interval = interval;
        build_temporal_history_query(
            &HistoryBranch::live_recorded(),
            slice::from_ref(&vehicle_id()),
            &compiled,
            &QueryNames::default(),
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read")
    }

    /// Clause 4.8 has the broker stamp `createdAt` and `modifiedAt` on every
    /// instance, so a page on either reads each stream's recorded rows in one
    /// part, ordered and bounded on the axis column, which its stream-led
    /// index keys.
    #[test]
    fn a_system_time_page_reads_one_recorded_part_ordered_on_the_axis_column() {
        let created = recorded_statement_on(TimeProp::Created, InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-system-time-page-reads-one-recorded-part-ordered-on-the-axis-column-1", created);
        let modified = recorded_statement_on(TimeProp::Modified, InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-a-system-time-page-reads-one-recorded-part-ordered-on-the-axis-column-2", modified);
    }

    /// A `lastN` on a system-time axis takes the last `n` of the recorded
    /// part on the axis column, and the last `n` of the parts joined on the
    /// instant they project.
    #[test]
    fn a_system_time_last_n_takes_the_last_instances_on_the_axis_column() {
        let statement = recorded_statement_on(TimeProp::Modified, InstancePage::LastN { n: count(5) }, one_day());
        assert_statement_snapshot!("history-a-system-time-last-n-takes-the-last-instances-on-the-axis-column", statement);
    }

    /// `observedAt` is the client's instant, so a page on it reads each
    /// stream's recorded rows whole through the axis index.
    #[test]
    fn an_observed_page_reads_each_stream_in_one_recorded_part() {
        let statement = recorded_statement_on(TimeProp::Observed, InstancePage::Forward { size: 100 }, one_day());
        assert_statement_snapshot!("history-an-observed-page-reads-each-stream-in-one-recorded-part", statement);
    }

    /// Every instance in the window is read when no page applies: the one
    /// LATERAL is the read of each entity, none reads a stream on its own.
    #[test]
    fn the_whole_history_reads_every_instance() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("history-the-whole-history-reads-every-instance", statement);
    }

    #[test]
    fn a_history_read_of_one_entity_or_several_reads_the_reference_once() {
        let location = "https://uri.etsi.org/ngsi-ld/location";
        let mut compiled = minimal_compiled();
        compiled.entities.geo = Some(CompiledGeoQuery::new(
            GeoRel::Near {
                max_distance: Some(PositiveDistance::from_str("2000").expect("a positive distance")),
                min_distance: None,
            },
            WrittenGeometry::from_encoded(r#"{"type": "Point", "coordinates": [4.5, 52.5]}"#, None)
                .expect("JSON text")
                .into_typed()
                .expect("a point"),
            location.parse().expect("valid attribute name"),
        ));
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs([(location.parse().expect("valid attribute name"), AttributeNameKey::from(3))]),
            ..QueryNames::default()
        };
        let reference = "ST_MakeValid(ST_GeomFromEWKB(";
        let once = format!("(SELECT{reference}");
        let sql_of = |entities: &[Identifier]| {
            statement_snapshot(
                &build_temporal_history_query(&HistoryBranch::live_recorded(), entities, &compiled, &names, StreamBound::OwnEdge)
                    .expect("a renderable history read"),
            )
            .split_whitespace()
            .collect::<String>()
        };
        let several = sql_of(&[vehicle_id(), "urn:ngsi-ld:Vehicle:2".parse().expect("valid entity id")]);
        assert!(several.contains(reference), "{several}");
        assert_eq!(several.matches(&once).count(), several.matches(reference).count(), "{several}");
        let single = sql_of(slice::from_ref(&vehicle_id()));
        assert!(single.contains(reference), "{single}");
        assert_eq!(single.matches(&once).count(), single.matches(reference).count(), "{single}");
    }
}
