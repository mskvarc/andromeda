//! PostgreSQL statements that read the temporal evolution of an entity.
//!
//! Clauses 5.6.11 onward define the temporal representation and the queries
//! over it. Answering one takes two stages (select the attribute instances a
//! request addresses, then read their history) plus a separate `time_bucket`
//! aggregation path for clause 4.5.19. This crate assembles all three from the
//! fragments the shared PostgreSQL query crate renders.
//!
//! Keeping it apart from the context statements is what makes a temporal
//! backend that is not PostgreSQL a wiring choice: a `ClickHouse` profile
//! replaces this crate and reuses the context statements unchanged.

mod aggregated_page;
pub mod aggregated_value;
pub mod aggregation;
pub mod aggregation_grid;
pub mod aggregation_group;
pub mod aggregation_grouping;
pub mod alias;
pub mod capped_count;
mod declared_datatype;
pub mod entity_reads;
pub mod group_key_form;
mod group_key_term;
mod group_key_text;
pub mod history;
mod in_effect_order;
pub mod kept_counts;
pub mod key_history;
mod key_spans;
mod language_map_order;
mod listed_period_page;
pub mod merged_aggregation;
mod nested_language_maps;
pub mod page_edges;
pub mod page_fill;
mod period_edge;
pub mod projected_members;
pub mod recorded_shape;
mod represented_filters;
mod returned_instances;
pub mod scope_history;
pub mod scope_in_force;
pub mod selected_parts;
pub mod settling_versions;
pub mod shape_mask;
pub mod shape_mask_walk;
pub mod split_filter_leaves;
pub mod split_part_rows;
pub mod stage1;
pub mod stream_bound;
pub mod stream_openings;
mod stream_page;
mod stream_parts;
mod stream_probes;
pub mod structured_json;
mod value_filters;
mod value_in_effect;
mod value_text;

/// The statements that read a page whose streams can be cut.
#[cfg(test)]
mod cut_page_statements_tests;
/// The statements that read the history of a page of Entities.
#[cfg(test)]
mod page_statements_tests;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-postgresql-query",
        "andromeda-postgresql-schema",
        "andromeda-postgresql-seaquery",
        "andromeda-postgresql-stored-form",
        "andromeda-postgresql-stored-values",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-representation",
        "andromeda-postgresql-seaquery",
    ],
    allow_production_dependencies: ["sea-query"],
}
