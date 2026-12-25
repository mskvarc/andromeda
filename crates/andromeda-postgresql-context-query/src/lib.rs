//! PostgreSQL statements that read current context information.
//!
//! Clause 3.1 calls an entity's current state *context information*; clauses
//! 5.6.3 and 5.9 define how it and the context source registrations that shadow
//! it are queried. This crate assembles those two `SELECT` statements from the
//! fragments `andromeda-postgresql-query` renders, and does nothing else: it
//! opens no connection, holds no pool, and returns `sea_query` statement trees
//! for the store to run through the SQL adapter.

mod carried_names;
mod carrier_coverage;
#[cfg(test)]
mod carrier_coverage_fixtures;
mod carrier_coverage_page;
pub mod carrier_page;
mod census_total;
mod count_walk;
pub mod csr;
pub mod entity;
mod entity_conditions;
pub mod entity_head;
pub mod entity_page;
pub mod entity_relations;
pub mod entity_total;
pub mod filter_reads;
#[cfg(test)]
mod fixed_instant_tests;
mod gated_page;
mod gated_page_planning;
mod gated_reads;
mod gated_steps;
mod geo_page;
#[cfg(test)]
mod geo_page_fixtures;
mod geo_target_planning;
pub mod horizon_read;
pub mod id_pattern_page;
mod indexed_geo_page;
pub mod keyed_count;
pub mod keyed_page;
mod leading_branch;
pub mod linked_targets;
mod nearest_matches;
mod nearest_page;
mod occupied_columns;
mod page_shape;
mod page_walk;
mod passed_over_planning;
mod plain_page;
pub mod selector_predicate;
mod value_order;
mod value_walk_page;
mod walk_cover;
mod walk_fences;
mod walk_selection;
mod walk_streams;
mod walked_column;
mod walked_cut;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-context-space",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-postgresql-branch",
        "andromeda-postgresql-encoding",
        "andromeda-postgresql-query",
        "andromeda-postgresql-schema",
        "andromeda-postgresql-seaquery",
        "andromeda-postgresql-stored-form",
        "andromeda-postgresql-stored-values",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-query",
        "andromeda-postgresql-encoding",
        "andromeda-postgresql-seaquery",
    ],
    allow_production_dependencies: ["sea-query"],
}
