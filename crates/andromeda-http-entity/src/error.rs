//! Focused classification helpers for every non-entity policy consumed by entity routes.

use andromeda_entity::error::EntityError;
use andromeda_entity_map::error::EntityMapError;
use andromeda_failure_classification::{
    classified_report::ClassifiedReport,
    entity_failure::classify_entity_error,
    forwarding_failure::classify_federation_error,
    internal_failure_summary::InternalFailureSummary,
    jsonld_failure::classify_jsonld_error,
    parameter_failure::classify_parameter_error,
    query_failure::classify_query_error,
};
use andromeda_federation::error::FederationError;
use andromeda_http_context_registry::response_rendering::{ResponseContextError, classify_response_context_error};
use andromeda_http_extraction::classification::classify_tenancy_error;
use andromeda_http_response::{
    entity_map_failure::classify_entity_map_error,
    link_target::NotAPostedQuery,
    posted_query_failure::classify_posted_query_error,
    problem_response::ProblemResponse,
    render_failure::classify_render_error,
};
use andromeda_jsonld::error::JsonLdError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
use andromeda_ngsi_ld_query::{query_error::QueryError, query_identity::QueryIdentityError};
use andromeda_ngsi_ld_render::error::RenderError;
use andromeda_ngsi_ld_request::{error::ParameterError, fragment_entity_id::FragmentEntityIdError};
use andromeda_posted_query::error::PostedQueryError;
use andromeda_tenancy::error::TenancyError;
use axum::http::Uri;
use thiserror::Error;

/// A single-entity retrieval that found the addressed entity nowhere.
#[derive(Debug, Error)]
#[error("entity {id} not found")]
struct EntityNotFound<'id> {
    /// The identifier the request addressed.
    id: &'id Identifier,
}

/// The clause 5.7.1.4 `ResourceNotFound` answer for the entity `id`.
pub(crate) fn entity_not_found(id: &Identifier, instance: &Uri) -> ProblemResponse {
    public_error(NgsiLdErrorType::ResourceNotFound, EntityNotFound { id }.to_string(), instance)
}

/// Classifies a typed failure consumed by the entity route binding.
pub trait EntityHttpClassify {
    /// Select its NGSI-LD category, binding status, and disclosure.
    fn classify_for_entity_http(&self) -> ClassifiedReport;
}

impl EntityHttpClassify for EntityError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_entity_error(self)
    }
}

// The identity of a query the broker already compiled is always writable, so a
// failure to write it is a fault of the broker.
impl EntityHttpClassify for QueryIdentityError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        ClassifiedReport::internal(self, InternalFailureSummary::QUERY_IDENTITY)
    }
}

impl EntityHttpClassify for EntityMapError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_entity_map_error(self)
    }
}

impl EntityHttpClassify for FederationError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_federation_error(self)
    }
}

impl EntityHttpClassify for ResponseContextError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_response_context_error(self)
    }
}

impl EntityHttpClassify for RenderError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_render_error(self, InternalFailureSummary::RESPONSE_RENDERING)
    }
}

impl EntityHttpClassify for ParameterError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_parameter_error(self)
    }
}

impl EntityHttpClassify for PostedQueryError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_posted_query_error(self)
    }
}

// A POST query handler is reached only on its own route, so a request whose
// path names no POST query binding is a wiring fault of the broker.
impl EntityHttpClassify for NotAPostedQuery {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        ClassifiedReport::internal(self, InternalFailureSummary::new("failed to page the posted query"))
    }
}

impl EntityHttpClassify for FragmentEntityIdError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        // Clause 5.4 requires a Fragment `id` to equal the target's; a Fragment
        // breaking it is not syntactically correct per clause 5.5.4.
        ClassifiedReport::public(NgsiLdErrorType::BadRequestData, self.to_string())
    }
}

impl EntityHttpClassify for JsonLdError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_jsonld_error(self)
    }
}

impl EntityHttpClassify for QueryError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_query_error(self)
    }
}

impl EntityHttpClassify for sonic_rs::Error {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        ClassifiedReport::internal(&JsonErrorText::new(self), InternalFailureSummary::RESPONSE_ENCODING)
    }
}

impl EntityHttpClassify for TenancyError {
    fn classify_for_entity_http(&self) -> ClassifiedReport {
        classify_tenancy_error(self)
    }
}

/// Construct a deliberate public failure and attach the inbound request URI.
pub(crate) fn public_error(error_type: NgsiLdErrorType, detail: impl Into<String>, instance: &Uri) -> ProblemResponse {
    ProblemResponse::classified(ClassifiedReport::public(error_type, detail), instance.clone())
}

/// Attach the inbound request URI while converting a typed result at the entity HTTP boundary.
pub trait EntityResultExt<T> {
    /// Convert the typed error through its exhaustive route-binding classifier and attach `instance`.
    ///
    /// # Errors
    ///
    /// Returns the [`ProblemResponse`] the error classifies to whenever `self`
    /// is `Err`; an `Ok` result passes through untouched.
    fn with_entity_instance(self, instance: &Uri) -> Result<T, ProblemResponse>;
}

impl<T, E> EntityResultExt<T> for Result<T, E>
where
    E: EntityHttpClassify,
{
    fn with_entity_instance(self, instance: &Uri) -> Result<T, ProblemResponse> {
        self.map_err(|error| ProblemResponse::classified(error.classify_for_entity_http(), instance.clone()))
    }
}
