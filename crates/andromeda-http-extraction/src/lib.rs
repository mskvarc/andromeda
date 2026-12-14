//! Reading an HTTP request into what Andromeda's bindings act on.
//!
//! The crate owns every `FromRequest` and `FromRequestParts` implementation, including endpoint-specific body and query extractors and generic focused tenant-state extraction. Beside them it owns what reading a request takes: the preconditions a body is held to, the admission of a body's text and the `@context` it names, the decoding of a body or query string into its typed model and the refusals that decoding answers with, the headers a request carries and a scoped answer echoes, and the identity a request keeps for a later one to be compared with, such as the `@context` as written that an `EntityMap` follow-up is held to. Extractors may decode policy input types but never invoke policy services or select operations.

pub mod accept;
pub mod accept_language;
pub mod addressed_uri;
pub mod admitted_payload;
pub mod admitted_temporal_query;
pub mod api_root;
pub mod api_root_scheme;
mod batch_array;
pub mod batch_body_refusal;
pub mod batch_item_decoding;
pub mod batch_item_refusal;
mod batch_text;
pub mod blocking_decode;
mod body_admission;
mod body_admission_refusal;
mod body_envelope;
pub mod body_only_query;
pub mod body_preconditions;
mod body_text;
pub mod classification;
mod content_kind;
pub mod content_length_precondition;
pub mod context;
pub mod context_target;
pub mod creating_targeted_tenant;
pub mod creating_tenant;
pub mod decode_fault;
pub mod entity_batch;
pub mod entity_id_batch;
pub mod entity_post_query;
pub mod entity_query;
pub mod entity_query_source;
mod fault_recording;
pub mod follow_up_context;
mod forwarded_element;
pub mod forwarded_field_trust;
pub mod forwarded_host;
pub mod forwarded_protocol;
pub mod json_payload;
pub mod json_value_budget;
pub mod jsonld;
pub mod language;
pub mod listener_scheme;
pub mod member_path;
pub mod not_json_document;
pub mod notification_body;
pub mod operation_hit_scope;
pub mod pagination_policy;
pub mod path_segment;
mod posted_reference;
pub mod prefer;
pub mod profile;
pub mod protocol;
pub mod query;
pub mod query_decoding;
pub mod query_refusal;
pub mod request_body_limit;
pub mod request_decode_bounds;
pub mod request_envelope;
pub mod request_json_value_limit;
pub mod request_links;
pub mod request_payload;
pub mod resource_location;
pub mod response_context_request;
mod route_path;
pub mod scoped_response;
pub mod snapshot;
pub mod snapshot_purge;
pub mod snapshot_scope_guard;
pub mod submitted_body;
pub mod temporal_delete_query;
pub mod temporal_query_source;
pub mod tenant;
pub mod tenant_state;
mod top_level_member;
pub mod typed_path;
pub mod undecodable_body;
pub mod via;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-configuration",
        "andromeda-context-space",
        "andromeda-failure-classification",
        "andromeda-http-headers",
        "andromeda-http-middleware",
        "andromeda-http-response",
        "andromeda-json-literal",
        "andromeda-jsonld",
        "andromeda-ngsi-ld-expansion",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-model",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-problem-details",
        "andromeda-ngsi-ld-query",
        "andromeda-ngsi-ld-render",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-request",
        "andromeda-ngsi-ld-vocabulary",
        "andromeda-persistence-failure",
        "andromeda-tenancy",
    ],
    allow_workspace_dev_dependencies: [
        "andromeda-ngsi-ld-model",
    ],
    allow_production_dependencies: ["axum", "tokio"],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();
