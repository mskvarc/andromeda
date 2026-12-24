//! The truth of every leaf of a temporal query's value, geo and scope filters
//! over the part of an entity this broker holds (clause 5.7.4.4
//! `splitEntities`).
//!
//! An entity a Context Source contributed a part of is judged on the union of
//! its parts. Every leaf of the filters is existential over the instances it
//! reads, so over the instances inside the window a leaf holds over the union
//! when it holds over any part, and the part held here is read with the probes
//! stage 1 conjoins, inside the window only: a Query Term reads the in-window
//! history, the geo-query the in-window `GeoProperty` instances, a scope
//! requirement the Scope events inside the window. The clause 4.11 instance in
//! effect when the window opens is the latest of its stream across every part,
//! which no part decides alone, so it is read apart and judged once the parts
//! are merged. A Query Term crossing a Relationship hop holds of no part here:
//! what it links to may be held elsewhere, in a later version too, so the
//! settlement judges it in memory over the targets of every part.
//!
//! An instance another part has a later version of is none of the entity (clause
//! 4.5.5.3), so the probes leave it out.
//!
//! The leaves are read for a list of identifiers over the catalogue, so each
//! probe names the Evolution by its identifier.

use crate::{
    selected_parts::selected_part_of,
    value_filters::{scope_history_target, temporal_geo_existential, windowed_instances},
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    split_filter::{FilterLeaf, SplitFilter},
    temporal::compiled::CompiledTemporalQuery,
};
use andromeda_postgresql_query::{
    error::RenderError,
    geo_reference::ReferenceReading,
    history_source::{HistoryBranch, HistoryOf, entity_rows::entity_rows},
    q_predicate::{instance_scan::InstanceScan, projection as q_filter},
    query_names::QueryNames,
    scope_predicate::pattern_condition,
    window_reach::WindowReach,
};
use andromeda_postgresql_schema::current::{E, Entities};
use andromeda_postgresql_seaquery::{literal::false_literal, statement_planning::StatementPlanning};
use sea_query::{Alias, Expr as SeaExpr, SelectStatement};

/// How PostgreSQL may plan the statement [`build_filter_leaf_truths`] builds:
/// any plan the plan cache chooses.
pub const LEAF_TRUTHS_PLANNING: StatementPlanning = StatementPlanning::Cached;

/// Build the statement reading, for every entity of `entity_ids` this broker
/// holds a part of that the query selects, its identifier and then one boolean
/// column per leaf of the query's filters, in the order [`SplitFilter::leaves`]
/// yields them.
///
/// An identifier this broker holds no such part of has no row. No leaf reads the instances `replaced` names, each a row of the `write_id` and the
/// `write_ordinal` it was recorded by.
///
/// # Errors
///
/// Returns [`RenderError`] when the geo-query cannot be rendered, exactly as
/// stage 1 does.
pub fn build_filter_leaf_truths(
    branch: &HistoryBranch,
    compiled: &CompiledTemporalQuery,
    entity_ids: &[Identifier],
    names: &QueryNames,
    replaced: Option<&SelectStatement>,
) -> Result<SelectStatement, RenderError> {
    let of = HistoryOf::Entity(SeaExpr::col((E, Entities::Id)));
    // clone: every probe of the window leaves the same instances out
    let window = windowed_instances(branch, compiled, &of).without(replaced.cloned());
    let mut select = SelectStatement::new();
    select.column((E, Entities::Id)).from(entity_rows(branch, E));
    for (position, leaf) in SplitFilter::of(&compiled.entities).leaves().enumerate() {
        let holds = match leaf {
            FilterLeaf::Term(term) if term.hops().is_empty() => q_filter::compile_term(term, &InstanceScan::History(&window), names).into(),
            FilterLeaf::Term(_) => false_literal(),
            FilterLeaf::Geo(_) => {
                temporal_geo_existential(&window, compiled, names, ReferenceReading::under(LEAF_TRUTHS_PLANNING))?.map_or_else(false_literal, Into::into)
            }
            FilterLeaf::ScopeRequirement(pattern) => pattern_condition(pattern, &scope_history_target(branch, compiled, &of, WindowReach::Inside)),
        };
        select.expr_as(holds, Alias::new(format!("leaf_{position}")));
    }
    select.cond_where(selected_part_of(compiled, &names.types, entity_ids));
    Ok(select.take())
}

#[cfg(test)]
mod tests {
    use crate::split_filter_leaves::build_filter_leaf_truths;
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        geo::compiled_geo_query::CompiledGeoQuery,
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        scope::scope_query::ScopeQuery,
        temporal::{
            compiled::CompiledTemporalQuery,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::{TemporalWindow, TimeInterval},
        },
        type_selection::TypeSelection,
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
    use iri_rs::IriBuf;
    use sea_query::{Expr as SeaExpr, Query};

    fn compiled(q: &str, geo: Option<CompiledGeoQuery>, scope: Option<&str>) -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(
                EntitySelection::builder()
                    .q(Some(CompiledFilter::new(
                        EXAMPLE_NAMESPACE
                            .expanded(q.parse::<Filter<Written>>().expect("q parses"))
                            .expect("the names expand"),
                        LanguageMatching::TagEquality,
                    )))
                    .geo(geo)
                    .scope_q(scope.map(|raw| raw.parse::<ScopeQuery>().expect("scopeQ parses")))
                    .build(),
            )
            .window(
                TemporalWindow::builder()
                    .timeproperty(TimeProp::Observed)
                    .interval(TimeInterval::After("2019-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("instant").get()))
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

    fn speed_known() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs([
                ("https://example.com/speed".parse().expect("valid attribute name"), AttributeNameKey::from(7)),
                (
                    "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
                    AttributeNameKey::from(9),
                ),
            ]),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    fn ids() -> Vec<Identifier> {
        ["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2"]
            .iter()
            .map(|id| id.parse().expect("valid identifier"))
            .collect()
    }

    #[test]
    fn one_column_per_leaf_in_leaf_order() {
        let geo = CompiledGeoQuery::new(
            GeoRel::Within,
            sonic_rs::from_value::<Geometry>(&sonic_rs::json!({"type": "Point", "coordinates": [1.0, 2.0]})).expect("point"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        );
        let compiled = compiled("\"https://example.com/speed\">50", Some(geo), Some("/Madrid"));
        let statement = build_filter_leaf_truths(&HistoryBranch::live(), &compiled, &ids(), &speed_known(), None).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-one-column-per-leaf-in-leaf-order", statement);
    }

    /// Clause 5.7.4.4 with clause 4.18: a local leaf reads the instances inside
    /// the window for `q` and the geo-query, and the Scope events inside it
    /// alone, the Scope in effect being the latest across every part.
    #[test]
    fn a_split_leaf_reads_inside_the_window_only() {
        let geo = CompiledGeoQuery::new(
            GeoRel::Within,
            sonic_rs::from_value::<Geometry>(&sonic_rs::json!({"type": "Point", "coordinates": [1.0, 2.0]})).expect("point"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        );
        let compiled = compiled("\"https://example.com/speed\">100", Some(geo), Some("/Madrid"));
        let statement = build_filter_leaf_truths(&HistoryBranch::live(), &compiled, &ids(), &speed_known(), None).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-a-split-leaf-reads-inside-the-window-only", statement);
    }

    /// What a Relationship links to can be held at any source, in a later version
    /// than the one here, so no part held here decides a hop leaf.
    #[test]
    fn a_hop_leaf_holds_of_no_part_held_here() {
        let compiled = compiled(
            "\"https://example.com/parkedIn\"{\"https://example.com/name\"}==\"Lot\";\"https://example.com/name\"==\"Bay\"",
            None,
            None,
        );
        let names = QueryNames {
            attributes: ResolvedNames::from_pairs([
                (
                    "https://example.com/parkedIn".parse().expect("valid attribute name"),
                    AttributeNameKey::from(11),
                ),
                ("https://example.com/name".parse().expect("valid attribute name"), AttributeNameKey::from(12)),
            ]),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        };
        let statement = build_filter_leaf_truths(&HistoryBranch::live(), &compiled, &ids(), &names, None).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-a-hop-leaf-holds-of-no-part-held-here", statement);
    }

    /// Clause 4.5.5.3: an instance another part has a later version of is none of
    /// the merged entity, so neither `q` nor the geo-query is judged by it.
    #[test]
    fn a_leaf_reads_no_instance_another_part_replaces() {
        let geo = CompiledGeoQuery::new(
            GeoRel::Within,
            sonic_rs::from_value::<Geometry>(&sonic_rs::json!({"type": "Point", "coordinates": [1.0, 2.0]})).expect("point"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        );
        let compiled = compiled("\"https://example.com/speed\">50", Some(geo), None);
        let replaced = Query::select().expr(SeaExpr::val("w")).expr(SeaExpr::val(3)).take();
        let statement = build_filter_leaf_truths(&HistoryBranch::live_recorded(), &compiled, &ids(), &speed_known(), Some(&replaced)).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-a-leaf-reads-no-instance-another-part-replaces", statement);
    }

    /// Clause 5.7.4.4 puts an Entity together from the local Entities whose types
    /// match, so a part recorded under another type decides no leaf.
    #[test]
    fn a_part_of_another_type_decides_no_leaf() {
        let mut compiled = compiled("\"https://example.com/speed\">50", None, Some("/Madrid"));
        let vehicle = TypeSelection::single(IriBuf::new("https://example.com/Vehicle").expect("an IRI").into());
        compiled.entities.selectors = vec![EntityConstraint::builder().type_selection(Some(vehicle)).build()];
        let names = QueryNames {
            types: ResolvedNames::from_pairs([("https://example.com/Vehicle".parse().expect("a type name"), EntityTypeNameKey::from(3))]),
            ..speed_known()
        };
        let statement = build_filter_leaf_truths(&HistoryBranch::live_recorded(), &compiled, &ids(), &names, None).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-a-part-of-another-type-decides-no-leaf", statement);
    }

    /// Clause 5.7.4.4: the leaves of a split query judge the part held here,
    /// which on the live branch includes the queued entries, the entity source
    /// and every leaf probe alike.
    #[test]
    fn the_leaf_truths_read_the_union() {
        let compiled = compiled("\"https://example.com/speed\">50", None, Some("/Madrid"));
        let statement = build_filter_leaf_truths(&HistoryBranch::live(), &compiled, &ids(), &speed_known(), None).expect("renders");
        assert_statement_snapshot!("split-filter-leaves-the-leaf-truths-read-the-union", statement);
    }
}
