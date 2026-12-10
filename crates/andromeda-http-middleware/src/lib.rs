//! Typed HTTP middleware the broker's HTTP crates build their stacks from.
//!
//! Each primitive is a concrete layer, service and future, so a stack of them
//! applied with one `Router::layer` allocates nothing per layer and per
//! request: no boxed future, no boxed service, and no clone of the rest of the
//! stack on every call. An [`exchange_hook::ExchangeHook`] reads or changes a
//! request and finishes its response; a [`request_guard::RequestGuard`]
//! admits a request or answers it in the wrapped service's place.

pub mod exchange_hook;
pub mod request_guard;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [],
    allow_workspace_dev_dependencies: [],
    allow_production_dependencies: ["axum"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
