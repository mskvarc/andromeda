//! The Attribute instances stage 2 reads: the represented ones of the
//! Attributes the response can hold.
//!
//! Clauses 5.7.3.5 and 5.7.4.5 reduce the Temporal Evolution of every selected
//! Entity "down to only contain the defined Entity members", whatever its
//! representation. Every statement of stage 2 reads through this condition, so
//! an Attribute the clause 4.21 projection leaves out is neither read nor
//! aggregated, takes no part in where a page is cut (clause 6.3.10), and
//! refuses no aggregation. Stage 1 selects Entities before the reduction, and
//! reads the represented instances without it.

use crate::{
    alias::Ah,
    entity_reads::read_entity_of,
    history::represented_instances,
    represented_filters::{HISTORY_REFERENCE_READING, met_restrictions},
};
use andromeda_ngsi_ld_query::{projection::returned_attributes::ReturnedAttributes, temporal::compiled::CompiledTemporalQuery};
use andromeda_postgresql_query::{
    error::RenderError,
    history_source::{HistoryBranch, HistoryOf},
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::pg_array::{is_any_of, is_none_of};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use iri_rs::IriBuf;
use sea_query::{Condition, Expr};

/// The instances of the Entity a stage 2 statement reads, under [`Ah`], that
/// the response to `compiled` is made of.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub(crate) fn returned_instances(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, names: &QueryNames) -> Result<Condition, RenderError> {
    let represented = represented_instances(branch, &read_entity_of(), compiled, names, HISTORY_REFERENCE_READING)?;
    Ok(of_returned_attributes(represented, compiled, names))
}

/// The instances of the Entity `of` names, under [`Ah`], that `q` and the
/// geo-query keep, read as [`returned_instances`] reads them; `None` when
/// neither narrows any.
///
/// # Errors
///
/// Returns [`RenderError`] as rendering the geo-query does.
pub(crate) fn instances_the_filters_keep(
    branch: &HistoryBranch,
    of: &HistoryOf,
    compiled: &CompiledTemporalQuery,
    names: &QueryNames,
) -> Result<Option<Condition>, RenderError> {
    met_restrictions(branch, of, compiled, names, HISTORY_REFERENCE_READING)
}

/// The rows `instances` admits under [`Ah`], of the Attributes the response to
/// `compiled` can hold.
///
/// An Attribute the dictionary never keyed has no history, so a `pick` naming
/// nothing else reads no instance and an `omit` naming it removes none.
pub(crate) fn of_returned_attributes(instances: Condition, compiled: &CompiledTemporalQuery, names: &QueryNames) -> Condition {
    let attribute = Expr::col((Ah, HistoryGrain::AttributeNameKey));
    let keys = |iris: &[&IriBuf]| {
        names
            .attributes
            .keys_of(iris.iter().map(|iri| iri.as_str()))
            .into_iter()
            .map(AttributeNameKey::get)
    };
    // `attrs` narrows the represented instances themselves, as the concerned
    // Attributes of clause 5.7.4.4 step S1.
    match ReturnedAttributes::of(&compiled.projection, &[]) {
        ReturnedAttributes::Every => instances,
        ReturnedAttributes::AllBut(iris) if iris.is_empty() => instances,
        ReturnedAttributes::Named(iris) => instances.add(is_any_of(attribute, keys(&iris))),
        ReturnedAttributes::AllBut(iris) => instances.add(is_none_of(attribute, keys(&iris))),
    }
}

#[cfg(test)]
mod tests {
    use crate::{capped_count::InstanceCount, history::build_temporal_history_query, page_edges::build_page_edges_query, stream_bound::StreamBound};
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        entity_selection::EntitySelection,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_page::InstancePage,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::TemporalWindow,
        },
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_snapshot::statement_snapshot, unnest::UnnestAliased};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use sea_query::SelectStatement;
    use std::slice;

    fn vehicle_id() -> Identifier {
        "urn:ngsi-ld:Vehicle:B9211".parse().expect("valid entity id")
    }

    fn attribute(name: &str) -> ExpandedProjectionTerm {
        ExpandedProjectionTerm::Attribute {
            iri: IriBuf::new(format!("https://example.com/{name}")).expect("valid IRI"),
            linked: Vec::new(),
        }
    }

    /// The dictionary knows `speed` under key 7 and `fuel` under key 8.
    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs([
                ("https://example.com/speed".parse().expect("valid attribute name"), AttributeNameKey::from(7)),
                ("https://example.com/fuel".parse().expect("valid attribute name"), AttributeNameKey::from(8)),
            ]),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    /// The instances `page` reads of every stream, in `format`, reduced by
    /// `projection`.
    fn compiled(format: TemporalFormat, page: InstancePage, projection: ExpandedProjection) -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().build())
            .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).build())
            .instances(InstanceSelection::builder().page(page).build())
            .representation(
                Representation::builder()
                    .format(format)
                    .aggr_methods(vec![AggrMethod::Max])
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .projection(projection)
            .build()
    }

    fn statement_of(format: TemporalFormat, projection: ExpandedProjection) -> UnnestAliased<SelectStatement> {
        build_temporal_history_query(
            &HistoryBranch::live_recorded(),
            slice::from_ref(&vehicle_id()),
            &compiled(format, InstancePage::Whole, projection),
            &names(),
            StreamBound::OwnEdge,
        )
        .expect("a renderable history read")
    }

    /// Clause 5.7.3.5 over the aggregated representation: only the instances
    /// of the picked Attribute are aggregated.
    #[test]
    fn a_pick_aggregates_the_picked_attributes_alone() {
        let picking = ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id, attribute("speed")]).build();
        let statement = statement_of(TemporalFormat::AggregatedValues, picking);
        assert_statement_snapshot!("returned-instances-a-pick-aggregates-the-picked-attributes-alone", statement);
    }

    #[test]
    fn an_omit_aggregates_every_attribute_but_the_omitted_ones() {
        let omitting = ExpandedProjection::builder()
            .omit(vec![ExpandedProjectionTerm::Type, attribute("speed"), attribute("fuel")])
            .build();
        let statement = statement_of(TemporalFormat::AggregatedValues, omitting);
        assert_statement_snapshot!("returned-instances-an-omit-aggregates-every-attribute-but-the-omitted-ones", statement);
    }

    #[test]
    fn a_pick_beside_an_omit_aggregates_what_the_omit_spares() {
        let both = ExpandedProjection::builder()
            .pick(vec![attribute("speed"), attribute("fuel")])
            .omit(vec![attribute("fuel")])
            .build();
        let statement = statement_of(TemporalFormat::AggregatedValues, both);
        assert_statement_snapshot!("returned-instances-a-pick-beside-an-omit-aggregates-what-the-omit-spares", statement);
    }

    /// A `pick` of keywords alone, and one of a name the dictionary never
    /// keyed, keep no Attribute.
    #[test]
    fn a_pick_keeping_no_recorded_attribute_reads_no_instance() {
        let keywords = ExpandedProjection::builder()
            .pick(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type])
            .build();
        let statement = statement_of(TemporalFormat::AggregatedValues, keywords);
        assert_statement_snapshot!("returned-instances-a-pick-of-keywords-alone-reads-no-instance", statement);
        let unknown = ExpandedProjection::builder().pick(vec![attribute("unknown")]).build();
        let statement = statement_of(TemporalFormat::AggregatedValues, unknown);
        assert_statement_snapshot!("returned-instances-a-pick-of-an-unrecorded-name-reads-no-instance", statement);
    }

    /// A projection naming keywords alone in its `omit` takes no Attribute
    /// away, so the statement is the one a request without a list reads with.
    #[test]
    fn an_omit_of_keywords_alone_reads_as_no_projection_does() {
        let omitting = ExpandedProjection::builder().omit(vec![ExpandedProjectionTerm::Type]).build();
        for format in [TemporalFormat::AggregatedValues, TemporalFormat::Normalized] {
            pretty_assertions::assert_eq!(
                statement_snapshot(&statement_of(format, omitting.clone())),
                statement_snapshot(&statement_of(format, ExpandedProjection::default()))
            );
        }
    }

    #[test]
    fn a_pick_reads_the_history_of_the_picked_attributes_alone() {
        let picking = ExpandedProjection::builder().pick(vec![attribute("speed")]).build();
        let statement = statement_of(TemporalFormat::Normalized, picking);
        assert_statement_snapshot!("returned-instances-a-pick-reads-the-history-of-the-picked-attributes-alone", statement);
    }

    /// Clause 6.3.10: the common cut of a page is the earliest any stream of
    /// the response makes, so an Attribute left out of it settles no edge.
    #[test]
    fn a_pick_settles_the_edges_of_the_picked_attributes_alone() {
        let picking = ExpandedProjection::builder().pick(vec![attribute("speed")]).build();
        let compiled = compiled(TemporalFormat::Normalized, InstancePage::Forward { size: 100 }, picking);
        let statement = build_page_edges_query(
            &HistoryBranch::live_recorded(),
            slice::from_ref(&vehicle_id()),
            &compiled,
            &names(),
            compiled.instances.page.directed().expect("a page walking every stream"),
            InstanceCount::UpTo(100_001),
        )
        .expect("a renderable edge read");
        assert_statement_snapshot!("returned-instances-a-pick-settles-the-edges-of-the-picked-attributes-alone", statement);
    }
}
