//! Stage 1's reading of a clause 4.21 projection as a selection criterion.
//!
//! Clause 5.7.4.5 reduces "every Entity within the payload body" to the Entity
//! members the projection defines, and an Entity it would reduce to no member at
//! all is not selected (`ProjectedMembers`). What the temporal representation of
//! an Entity carries is decided by the steps of clause 5.7.4.4 that precede the
//! projection: the window and the `attrs` of step S1, the instances of an
//! Attribute that `q` or the geo-query names reduced to those meeting them, and
//! the `datasetId` of step S8. So the Attribute half of the criterion asks
//! whether any instance stage 2 would represent belongs to an Attribute the
//! projection keeps, reusing the very filter stage 2 reads its rows with; and
//! the `scope` half, when the projection keeps `scope`, whether any scope event
//! stage 2 would represent overlaps the window.

use crate::{alias::Ah, history::represented_instances, scope_history::scope_is_selected};
use andromeda_ngsi_ld_query::{
    projection::projected_members::{ProjectedMembers, ScopeRetention},
    temporal::compiled::CompiledTemporalQuery,
};
use andromeda_postgresql_query::{
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, scope_rows::scope_rows},
    query_names::QueryNames,
    scope_validity::{ScopeEvent, overlaps_window, positioned_on_axis, scope_history_axis},
    window_reach::WindowReach,
};
use andromeda_postgresql_schema::current::{E, Entities};
use andromeda_postgresql_seaquery::{
    literal::int_literal,
    pg_array::{is_any_of, is_none_of},
};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Condition, Expr, Query, SelectStatement, SimpleExpr};

/// The condition an entity of the stage 1 `e` relation has to satisfy for the
/// query's projection to leave it a member; `None` when every entity does.
///
/// The geo-query's reference is read as `reading` says.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub fn projected_member_condition(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    reading: ReferenceReading,
) -> Result<Option<Condition>, RenderError> {
    let projected = &compiled.entities.projected_members;
    // The projected names are compared by the dictionary keys they resolved
    // to: a name never keyed names no recorded attribute, so it neither keeps
    // nor spares one.
    let attribute = Expr::col((Ah, HistoryGrain::AttributeNameKey));
    let keys = names.attributes.keys_of(projected.names()).into_iter().map(AttributeNameKey::get);
    let (kept_names, scope) = match projected {
        ProjectedMembers::Unconditional => return Ok(None),
        ProjectedMembers::AnyOf { scope, .. } => (is_any_of(attribute, keys), *scope),
        ProjectedMembers::AnyBesides { scope, .. } => (is_none_of(attribute, keys), *scope),
    };
    let attribute = Expr::exists(represented_attribute(branch, compiled, names, kept_names, reading)?);
    Ok(Some(match scope {
        ScopeRetention::Kept if scope_is_selected(compiled) => Condition::any().add(attribute).add(Expr::exists(represented_scope(branch, compiled))),
        ScopeRetention::Kept | ScopeRetention::Removed => Condition::all().add(attribute),
    }))
}

/// The instances of the entity stage 2 would represent, restricted to the
/// Attributes whose names satisfy `kept_names`.
fn represented_attribute(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
    kept_names: SimpleExpr,
    reading: ReferenceReading,
) -> Result<SelectStatement, RenderError> {
    let of = of_selected_entity();
    let mut probe = Query::select();
    probe
        .expr(int_literal(1))
        .from(attribute_rows(branch, &of, Ah))
        .cond_where(represented_instances(branch, &of, compiled, names, reading)?)
        .cond_where(kept_names);
    Ok(probe.take())
}

/// The scope events of the entity whose clause 4.18 validity overlaps the
/// window, which is what the scope half of stage 2 represents.
fn represented_scope(branch: &HistoryBranch, compiled: &CompiledTemporalQuery) -> SelectStatement {
    let axis = scope_history_axis(compiled.window.timeproperty);
    let mut probe = Query::select();
    probe
        .expr(int_literal(1))
        .from(scope_rows(branch, &of_selected_entity(), ScopeEvent))
        .cond_where(positioned_on_axis(axis))
        .cond_where(overlaps_window(
            axis,
            compiled.window.interval,
            WindowReach::InsideAndInEffect,
            branch,
            &of_selected_entity(),
        ));
    probe.take()
}

/// The history of the entity of the stage 1 `e` relation.
fn of_selected_entity() -> HistoryOf {
    HistoryOf::Entity(Expr::col((E, Entities::Id)))
}

#[cfg(test)]
mod tests {
    use crate::projected_members::projected_member_condition;
    use andromeda_ngsi_ld_lexicon::{temporal_format::TemporalFormat, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        entity_selection::EntitySelection,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_postgresql_query::{geo_reference::ReferenceReading, history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use sea_query::{Query, SelectStatement};

    fn compiled(projection: &ExpandedProjection) -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().projected_members(ProjectedMembers::of(projection)).build())
            .window(
                TemporalWindow::builder()
                    .timeproperty(TimeProp::Observed)
                    .interval(TimeInterval::After(
                        "2024-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("valid instant").get(),
                    ))
                    .build(),
            )
            .instances(InstanceSelection::builder().build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::Normalized)
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    fn speed() -> ExpandedProjectionTerm {
        ExpandedProjectionTerm::Attribute {
            iri: IriBuf::new("https://example.com/speed".to_string()).expect("valid IRI"),
            linked: Vec::new(),
        }
    }

    /// The dictionary knows `speed` under key 7.
    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs([("https://example.com/speed".parse().expect("valid attribute name"), AttributeNameKey::from(7))]),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    fn rendered(compiled: &CompiledTemporalQuery) -> Option<SelectStatement> {
        projected_member_condition(&HistoryBranch::live(), compiled, &names(), ReferenceReading::Inline)
            .expect("a renderable projection")
            .map(|condition| Query::select().cond_where(condition).to_owned())
    }

    /// A projection that keeps `id` leaves every entity a member.
    #[test]
    fn a_projection_keeping_id_adds_no_condition() {
        assert!(rendered(&compiled(&ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id]).build())).is_none());
        assert!(rendered(&compiled(&ExpandedProjection::default())).is_none());
    }

    /// Clause 5.7.4.5: a `pick` keeps an entity only through an in-window
    /// instance of a picked Attribute.
    #[test]
    fn a_pick_probes_the_represented_instances_of_the_picked_attributes() {
        let statement = rendered(&compiled(&ExpandedProjection::builder().pick(vec![speed()]).build())).expect("a condition");
        assert_statement_snapshot!("projected-members-a-pick-probes-the-represented-instances-of-the-picked-attributes", statement);
    }

    /// Clause 4.5.19.0 gives an aggregated representation no Scope, so a `pick`
    /// of `scope` keeps an entity a member through it in the instances alone.
    #[test]
    fn a_pick_of_the_scope_keeps_an_entity_in_no_aggregated_representation() {
        let picking = ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Scope]).build();
        let mut aggregated = compiled(&picking);
        aggregated.representation.format = TemporalFormat::AggregatedValues;
        let statement = rendered(&aggregated).expect("a condition");
        assert_statement_snapshot!("projected-members-a-pick-of-the-scope-keeps-an-entity-aggregated", statement);
        let statement = rendered(&compiled(&picking)).expect("a condition");
        assert_statement_snapshot!("projected-members-a-pick-of-the-scope-keeps-an-entity-normalized", statement);
    }

    /// Clause 5.7.4.4 step S8 precedes the projection, so the instances the
    /// `datasetId` parameter removes keep no entity alive.
    #[test]
    fn the_dataset_step_bounds_the_instances_that_keep_an_entity() {
        let mut query = compiled(&ExpandedProjection::builder().pick(vec![speed()]).build());
        query.instances.dataset_id_filter = vec!["urn:ngsi-ld:Dataset:one".parse::<DatasetSelector>().expect("a valid dataset selector")];
        let statement = rendered(&query).expect("a condition");
        assert_statement_snapshot!("projected-members-the-dataset-step-bounds-the-instances-that-keep-an-entity", statement);
    }

    /// An `omit` of `id` and `type` keeps an entity through any other
    /// Attribute's instance, or through the scope it spares.
    #[test]
    fn an_omit_probes_every_other_attribute_and_the_spared_scope() {
        let statement = rendered(&compiled(
            &ExpandedProjection::builder()
                .omit(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type, speed()])
                .build(),
        ))
        .expect("a condition");
        assert_statement_snapshot!("projected-members-an-omit-probes-every-other-attribute-and-the-spared-scope", statement);
    }
}
