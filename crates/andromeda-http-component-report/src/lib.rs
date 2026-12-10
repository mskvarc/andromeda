//! Focused HTTP serialization and routing for active broker component reports.

pub mod error;
pub mod handler;
pub mod report;
pub mod routes;
pub mod state;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-component-report",
        "andromeda-failure-classification",
        "andromeda-http-extraction",
        "andromeda-http-middleware",
        "andromeda-http-response",
        "andromeda-ngsi-ld-lexicon",
    ],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["axum"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
