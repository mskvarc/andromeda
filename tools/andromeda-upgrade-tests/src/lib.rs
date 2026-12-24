//! Upgrade rehearsals: a database built at the schema a released version
//! sealed, seeded with the data that version stored, then brought to the schema
//! this build embeds.
//!
//! The broker's own migration sets do the work, so the rehearsal runs the
//! migrations a deployed tenant runs, in the order it runs them. Each rehearsal
//! creates a database of its own on a PostgreSQL server with the `PostGIS`,
//! `TimescaleDB` and `ltree` extensions, so rehearsals run side by side without
//! sharing state. Nothing here reaches a broker over the network.

/// The tenant schema as each stable release sealed it.
pub mod release_schema;
/// The database one rehearsal runs in.
pub mod upgrade_database;
/// What can go wrong creating, migrating or dropping a rehearsal database.
pub mod upgrade_database_error;
/// The PostgreSQL server the rehearsals run on.
pub mod upgrade_server;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-context-space",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-postgresql-branch",
        "andromeda-postgresql-context-store",
        "andromeda-postgresql-pool",
        "andromeda-retry",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-configuration",
        "andromeda-context-commit",
        "andromeda-http-headers",
        "andromeda-json-literal",
        "andromeda-ngsi-ld-entity",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-notification",
        "andromeda-postgresql-attribute-instance",
        "andromeda-postgresql-encoding",
        "andromeda-postgresql-name-dictionary",
        "andromeda-postgresql-seaquery",
        "andromeda-postgresql-stored-values",
        "andromeda-postgresql-temporal-store",
        "andromeda-snapshot",
        "andromeda-subscription",
        "andromeda-subscription-forwarding",
        "andromeda-temporal",
        "andromeda-tenancy",
    ],
    allow_production_dependencies: ["sqlx"],
}
