//! The scope half of stage 2: the reified temporal scope of the entities of
//! a page.
//!
//! Clause 4.18 makes the Scope "a special scope Property that is non-reified in
//! the normalized Entity representation and reified in the temporal
//! representation of an Entity", and clause 4.5.6 has that reified form carry
//! the four non-reified Temporal Properties. It is stored apart from attribute
//! history: `scope_history` hangs off the temporal entity and has no attribute
//! stream, because clause 4.5.4 gives a Scope no dataset dimension and no
//! attribute family, so the temporal representation is assembled from two
//! statements rather than one, and this is the second of them.
//!
//! What it selects is not the events inside the window. Clause 4.18 makes a
//! Scope "valid from the time it has been set until the time it has been
//! explicitly removed", so the statement selects every event whose validity
//! interval overlaps the window, which is what carries annex C clause C.5.16's
//! Vehicle B9211 (scoped at 11:00, queried between 12:00 and 13:00) into the
//! answer with the 11:00 instant the annex renders.

use crate::entity_reads::{each_entity, in_page_order};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{projection::expanded_projection_term::ExpandedProjectionTerm, temporal::compiled::CompiledTemporalQuery};
use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
use andromeda_postgresql_query::{
    history_source::{HistoryBranch, HistoryOf, scope_rows::scope_rows},
    scope_validity::{ScopeEvent, listed_in_window, positioned_on_axis, scope_history_axis},
};
use andromeda_postgresql_schema::temporal::ScopeHistory;
use andromeda_postgresql_seaquery::unnest::UnnestAliased;
use sea_query::{Alias, Asterisk, Expr, Order, Query, SelectStatement};

/// The name the statement projects the requested axis under.
///
/// It is the instant that identifies one scope event, and the store folds the
/// rows sharing it into one instance. Projecting it under a fixed name is what
/// lets the store group without having to be told which of the four Temporal
/// Properties clause 5.2.21 the request selected.
pub const SCOPE_EVENT_AT: &str = "scope_event_at";

/// Whether the representation the request asks for carries the reified scope at
/// all: neither its `attrs` selection nor its projection leaves it out, and
/// clause 4.5.19.0 gives an aggregated representation no Scope.
///
/// Table 6.18.3.2-1 makes `attrs` "a synonym for a combination of the pick and
/// q parameters", and `pick` names Entity members ("id", "type", "scope" or an
/// Attribute name), so a temporal query may name `scope` there; annex C clause
/// C.5.16 does exactly that with `attrs=speed,scope`. An `attrs` that names
/// other members and not `scope` therefore excludes it, and an absent `attrs`
/// selects everything the temporal representation carries.
#[must_use]
pub fn scope_is_selected(compiled: &CompiledTemporalQuery) -> bool {
    let named = compiled.instances.attr_filter.is_empty()
        || compiled
            .instances
            .attr_filter
            .iter()
            .any(|attribute| attribute.as_str() == expanded_properties::SCOPE.as_str());
    named && compiled.projection.keeps(&ExpandedProjectionTerm::Scope) && !compiled.representation.format.is_aggregated()
}

/// Build the scope half of stage 2: the scope events of each of `entity_ids`
/// whose clause 4.18 validity interval overlaps the compiled window, every
/// row beside the identifier of its Entity ([`each_entity`]).
///
/// Every row is returned, ordered by the Entity and then so that the rows of a
/// single event arrive together: clause 4.18 admits at most one instance of
/// the scope Property per Entity and renders more than one Scope as a JSON
/// array, so the several rows a multi-Scope write lands at one instant are one
/// rendered instance. One write can still state several instances: clause
/// 4.5.7 makes the temporal representation of a Property "an Array of JSON-LD
/// objects, each one representing an instance of the referred Property [...]
/// at a particular point in time", so the instant separates the events and
/// the write identity alone does not. The events of one write share their
/// `createdAt` and `modifiedAt`, so its rows come by their `observedAt` first.
///
/// `lastN` does not bound this statement. Clause 5.7.4.4 defines it over "a
/// number, n, of Attribute instances", and clause 4.5.6 names the Scope beside
/// "each Property and Relationship" rather than among them; the events the
/// window admits are what the representation carries.
#[must_use]
pub fn build_scope_history_query(branch: &HistoryBranch, entity_ids: &[Identifier], compiled: &CompiledTemporalQuery) -> UnnestAliased<SelectStatement> {
    let axis = scope_history_axis(compiled.window.timeproperty);
    // Clause 5.6.6 leaves the Temporal Evolution standing when the entity is
    // deleted, so the scope source reads the identity from the temporal
    // catalogue and never from current state.
    let mut select = each_entity(entity_ids, ScopeEvent, |of| {
        let mut events = Query::select();
        events
            .column((ScopeEvent, Asterisk))
            .from(scope_rows(branch, of, ScopeEvent))
            .cond_where(positioned_on_axis(axis))
            .cond_where(listed_in_window(compiled.window.timeproperty, compiled.window.interval, branch, of));
        events.take()
    });
    project_scope_event(&mut select, axis);
    order_scope_events(&mut select, axis);
    in_page_order(select)
}

/// Every scope event `branch` holds of the Entity `entity_id`, the rows of one
/// event together, in the order of `observedAt`, which each carries.
#[must_use]
pub fn every_scope_event(branch: &HistoryBranch, entity_id: &Identifier) -> SelectStatement {
    let axis = ScopeHistory::ObservedAt;
    let mut select = Query::select();
    project_scope_event(&mut select, axis);
    order_scope_events(&mut select, axis);
    select
        .from(scope_rows(branch, &HistoryOf::Entity(Expr::val(entity_id.as_str())), ScopeEvent))
        .cond_where(positioned_on_axis(axis))
        .take()
}

/// Project every column one scope event row is read back from, the event read
/// under [`ScopeEvent`] and positioned on `axis`.
pub(crate) fn project_scope_event(select: &mut SelectStatement, axis: ScopeHistory) {
    for column in [
        ScopeHistory::RecordedAt,
        ScopeHistory::WriteId,
        ScopeHistory::WriteOrdinal,
        ScopeHistory::ValueKind,
        ScopeHistory::ObservedAt,
        ScopeHistory::CreatedAt,
        ScopeHistory::ModifiedAt,
        ScopeHistory::DeletedAt,
        // The Scope as it was written: the `ltree` label path beside it forgets
        // the optional leading `/` of clause 4.18, and clause 4.6.4 has the
        // broker "return the original content".
        ScopeHistory::VerbatimScopePath,
    ] {
        select.expr(Expr::col((ScopeEvent, column)));
    }
    // The requested axis under a fixed name: it is what separates one scope
    // event from the next, and clause 4.5.7 lets one write state several
    // instances of a Property "at a particular point in time" each.
    select.expr_as(Expr::col((ScopeEvent, axis)), Alias::new(SCOPE_EVENT_AT));
}

/// Order the scope events read under [`ScopeEvent`] so that the rows of one
/// event arrive together, events in order on `axis`.
pub(crate) fn order_scope_events(select: &mut SelectStatement, axis: ScopeHistory) {
    select
        .order_by((ScopeEvent, axis), Order::Asc)
        .order_by((ScopeEvent, ScopeHistory::RecordedAt), Order::Asc)
        .order_by((ScopeEvent, ScopeHistory::WriteId), Order::Asc)
        .order_by((ScopeEvent, ScopeHistory::ObservedAt), Order::Asc)
        .order_by((ScopeEvent, ScopeHistory::WriteOrdinal), Order::Asc);
}

#[cfg(test)]
mod tests {
    use crate::scope_history::{build_scope_history_query, every_scope_event, scope_is_selected};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        entity_selection::EntitySelection,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
    use andromeda_postgresql_query::history_source::HistoryBranch;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, unnest::UnnestAliased};
    use iri_rs::IriBuf;
    use sea_query::SelectStatement;
    use std::slice;

    fn vehicle_id() -> Identifier {
        "urn:ngsi-ld:Vehicle:B9211".parse().expect("valid entity id")
    }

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

    fn statement_of(compiled: &CompiledTemporalQuery) -> UnnestAliased<SelectStatement> {
        build_scope_history_query(&HistoryBranch::live(), slice::from_ref(&vehicle_id()), compiled)
    }

    fn iri(raw: &str) -> IriBuf {
        IriBuf::new(raw.to_string()).expect("valid IRI")
    }

    /// Clause 5.6.6 leaves the evolution standing when the entity is deleted,
    /// so the statement reaches the entity through the Scope row's identity
    /// row and names neither the current state nor an attribute stream a Scope
    /// never has.
    #[test]
    fn the_scope_read_reaches_the_entity_through_the_temporal_catalogue() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-the-scope-read-reaches-the-entity-through-the-temporal-catalogue", statement);
    }

    /// A capture reads back every event a branch holds, whatever window it was
    /// stored for.
    #[test]
    fn every_event_of_an_entity_is_read_in_the_order_of_its_instants() {
        assert_statement_snapshot!(
            "scope-history-every-event-of-an-entity-is-read-in-the-order-of-its-instants",
            every_scope_event(&HistoryBranch::live_recorded(), &vehicle_id())
        );
    }

    /// Clause 4.5.6 gives the reified scope all four Temporal Properties, so
    /// each is projected from its own column and the operational write clock is
    /// projected for ordering alone.
    #[test]
    fn all_four_axes_are_projected_beside_the_write_identity() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-all-four-axes-are-projected-beside-the-write-identity", statement);
    }

    /// The Scope is read back from the text it was written in, never rebuilt
    /// from its label path.
    #[test]
    fn the_written_scope_is_projected() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-the-written-scope-is-projected", statement);
    }

    /// Clause 4.18: a Scope set before the window and never removed is valid
    /// throughout it. Annex C clause C.5.16 renders exactly that instant for
    /// Vehicle B9211, so the window must not be a membership test on the event.
    #[test]
    fn a_between_window_carries_forward_the_scope_that_was_already_valid() {
        let mut compiled = minimal_compiled();
        compiled.window.interval = TimeInterval::Between {
            from: "2018-08-01T12:00:00Z".parse().expect("valid instant"),
            to: "2018-08-01T13:00:00Z".parse().expect("valid instant"),
        };
        let statement = statement_of(&compiled);
        assert_statement_snapshot!("scope-history-a-between-window-carries-forward-the-scope-that-was-already-valid", statement);
    }

    /// The rows of one event arrive together and in write order, which is what
    /// lets the store fold a multi-Scope write into the single instance clause
    /// 4.18 allows an Entity.
    #[test]
    fn the_rows_of_one_event_are_ordered_together() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-the-rows-of-one-event-are-ordered-together", statement);
    }

    /// Clause 4.5.7 lets one write state several instances of a Property, each
    /// "at a particular point in time", so the instant that separates two scope
    /// events is projected under a fixed name for the store to group on.
    #[test]
    fn the_requested_axis_is_projected_as_the_event_instant() {
        let on_observed = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-the-requested-axis-is-projected-as-the-event-instant-1", on_observed);

        let mut on_modified = minimal_compiled();
        on_modified.window.timeproperty = TimeProp::Modified;
        let on_modified = statement_of(&on_modified);
        assert_statement_snapshot!("scope-history-the-requested-axis-is-projected-as-the-event-instant-2", on_modified);
    }

    /// Clause 5.2.21: the requested `timeproperty` positions the scope event,
    /// exactly as it positions an attribute instance.
    #[test]
    fn each_time_property_positions_the_scope_read_on_its_own_column() {
        let mut observed = minimal_compiled();
        observed.window.timeproperty = TimeProp::Observed;
        let observed = statement_of(&observed);
        assert_statement_snapshot!("scope-history-each-time-property-positions-the-scope-read-on-its-own-column-1", observed);
        let mut created = minimal_compiled();
        created.window.timeproperty = TimeProp::Created;
        let created = statement_of(&created);
        assert_statement_snapshot!("scope-history-each-time-property-positions-the-scope-read-on-its-own-column-2", created);
        let mut modified = minimal_compiled();
        modified.window.timeproperty = TimeProp::Modified;
        let modified = statement_of(&modified);
        assert_statement_snapshot!("scope-history-each-time-property-positions-the-scope-read-on-its-own-column-3", modified);
        let mut deleted = minimal_compiled();
        deleted.window.timeproperty = TimeProp::Deleted;
        let deleted = statement_of(&deleted);
        assert_statement_snapshot!("scope-history-each-time-property-positions-the-scope-read-on-its-own-column-4", deleted);
    }

    /// Table 6.18.3.2-1 makes `attrs` a synonym for `pick`, which names Entity
    /// members, so annex C clause C.5.16's `attrs=speed,scope` reaches the
    /// scope while an `attrs` naming other members alone does not.
    #[test]
    fn the_attrs_selection_decides_whether_the_scope_is_read() {
        let mut unfiltered = minimal_compiled();
        assert!(scope_is_selected(&unfiltered));

        unfiltered.instances.attr_filter = vec![iri("https://uri.etsi.org/ngsi-ld/default-context/speed")];
        assert!(!scope_is_selected(&unfiltered));

        unfiltered.instances.attr_filter = vec![
            iri("https://uri.etsi.org/ngsi-ld/default-context/speed"),
            iri(expanded_properties::SCOPE.as_str()),
        ];
        assert!(scope_is_selected(&unfiltered));
    }

    /// Clause 4.21 names `scope` as a keyword of the projection, so a `pick`
    /// not listing it and an `omit` listing it leave it unread.
    #[test]
    fn the_projection_decides_whether_the_scope_is_read() {
        let projected = |projection: ExpandedProjection| {
            let mut compiled = minimal_compiled();
            compiled.projection = projection;
            scope_is_selected(&compiled)
        };
        let pick = |term| ExpandedProjection::builder().pick(vec![term]).build();
        let omit = |term| ExpandedProjection::builder().omit(vec![term]).build();
        assert!(projected(pick(ExpandedProjectionTerm::Scope)));
        assert!(!projected(pick(ExpandedProjectionTerm::Id)));
        assert!(!projected(omit(ExpandedProjectionTerm::Scope)));
        assert!(projected(omit(ExpandedProjectionTerm::Id)));
    }

    /// Clause 4.5.19.0 lists `id`, `type`, `@context` and the Attributes as
    /// the members of an aggregated representation, and no Scope.
    #[test]
    fn an_aggregated_representation_reads_no_scope() {
        for format in [TemporalFormat::AggregatedValues, TemporalFormat::GroupedValues] {
            let mut compiled = minimal_compiled();
            compiled.representation.format = format;
            assert!(!scope_is_selected(&compiled), "{format:?}");
        }
    }

    /// Clause 4.18: the reified Scope of the live branch includes the Scope
    /// entries still queued for the entity.
    #[test]
    fn the_scope_history_read_unions_pending_scope_entries() {
        let statement = statement_of(&minimal_compiled());
        assert_statement_snapshot!("scope-history-the-scope-history-read-unions-pending-scope-entries", statement);
    }
}
