//! HTTP binding for current and temporal Entity Map lifecycle operations.

mod creation;
pub mod error;
mod expiry_update_refusal;
mod handler;
mod membership_window;
mod query_creation;
pub mod routes;
pub mod state;
mod validation;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-context-space",
        "andromeda-entity",
        "andromeda-entity-map",
        "andromeda-extensions",
        "andromeda-failure-classification",
        "andromeda-federation",
        "andromeda-http-context-registry",
        "andromeda-http-extraction",
        "andromeda-http-headers",
        "andromeda-http-middleware",
        "andromeda-http-response",
        "andromeda-http-temporal",
        "andromeda-jsonld",
        "andromeda-linked-retrieval",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-problem-details",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-render",
        "andromeda-ngsi-ld-request",
        "andromeda-temporal",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: ["andromeda-persistence-failure"],
    allow_production_dependencies: ["axum"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
