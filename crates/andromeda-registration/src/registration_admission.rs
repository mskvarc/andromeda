//! The validation a Context Source Registration create runs before it reads or
//! writes anything (clause 5.9.2.4).
//!
//! Every rule a create body is held to that needs no store runs here: the
//! geometry bounds, the NGSI-LD Null refusal, the expansion of its terms under
//! the request's `@context`, the shape Table 5.2.9-1 gives a registration and
//! the forwarding `@context` its `contextSourceInfo` names. Clause 5.5.4
//! validation comes first, so a body both invalid and naming a taken
//! identifier is refused as invalid. Nothing here reaches the store, so a
//! request is judged by it before the tenant it names is provisioned; the
//! identifier lookup, the conflict checks of clause 5.9.2.4 and the write are
//! the service's.

use crate::{
    context_source_properties::expand_context_source_properties,
    error::RegistrationError,
    geometry::admit_registration_geometries,
    registration_body::RegistrationBody,
    store::create_params::CreateCsrParams,
    validation::{RegistrationShape, validate_shape},
};
use andromeda_jsonld::{engine::processor::JsonLdEngine, user_context_admission::AdmittedContext};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryCensusLimits;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::mem::take;

/// The store-free validation of a registration create.
pub struct RegistrationAdmission {
    /// Expands a registration's terms and resolves the forwarding `@context`
    /// it names.
    pub(crate) engine: JsonLdEngine,
    /// The bounds a geometry a registration writes stays within.
    pub(crate) geometry_limits: GeometryCensusLimits,
}

/// A registration create body the validation admitted, expanded into what the
/// store is given.
///
/// Only [`RegistrationAdmission::admit`] constructs one, so holding one proves
/// the body passed every rule a create needs no store for.
#[derive(Debug)]
pub struct AdmittedRegistration {
    /// The identifier the body names, `None` when the broker mints one.
    pub(crate) id: Option<Identifier>,
    /// The registration as the store writes it.
    pub(crate) params: CreateCsrParams,
}

impl RegistrationAdmission {
    /// The validation expanding with `engine` and holding a written geometry
    /// within `geometry_limits`.
    #[must_use]
    pub const fn new(engine: JsonLdEngine, geometry_limits: GeometryCensusLimits) -> RegistrationAdmission {
        RegistrationAdmission { engine, geometry_limits }
    }

    /// The JSON-LD processor the validation expands with, which also admits
    /// the request's user `@context` (clause 5.5.7).
    #[must_use]
    pub const fn engine(&self) -> &JsonLdEngine {
        &self.engine
    }

    /// Validate the create body `body`, whose terms are expanded under
    /// `context`.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationError::Validation`] when a member of the body
    /// falls outside Table 5.2.9-1 or holds the NGSI-LD Null,
    /// [`RegistrationError::GeometryTooLarge`] when a geometry holds more than
    /// the broker accepts, and [`RegistrationError::JsonLd`] when the body
    /// cannot be expanded or the `contextSourceInfo` `jsonldContext` cannot be
    /// retrieved or processed.
    pub async fn admit(&self, body: RegistrationBody, context: &AdmittedContext) -> Result<AdmittedRegistration, RegistrationError> {
        // Counted before the body is expanded.
        admit_registration_geometries(body.geometries(), self.geometry_limits)?;
        body.refuse_ngsi_ld_null_properties()?;
        let mut body = body;
        let id = body.id.take();
        let properties = expand_context_source_properties(&self.engine, take(&mut body.additional_properties), context).await?;
        if let Some(information) = body.information.as_set_mut() {
            self.expand_information(information, context).await?;
        }
        let mut params = body.into_create_params()?;
        params.additional_properties = properties;
        let source_info = validate_shape(&RegistrationShape {
            mode: params.mode,
            information: &params.information,
            operations: &params.operations,
            context_source_info: params.context_source_info.as_deref(),
            expires_at: params.expires_at,
        })?;
        self.admit_forwarding_context(&source_info).await?;
        Ok(AdmittedRegistration { id, params })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::RegistrationError,
        registration_admission::RegistrationAdmission,
        registration_body::RegistrationBody,
        service_fixture::{geometry_limits, offline_engine},
    };
    use andromeda_jsonld::{
        context_spec::ContextSpec,
        user_context_admission::{SubmittedContext, admit_user_context},
    };
    use andromeda_ngsi_ld_model::request_body::RequestBody;
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use sonic_rs::{Value, json};

    fn body(document: &Value) -> RegistrationBody {
        RegistrationBody::from_request_text(document.to_string().as_bytes(), ContextReading::keyword_spellings()).expect("a registration body")
    }

    /// The validation standing alone, built from nothing that reaches a store,
    /// as the one a request naming a tenant not provisioned yet is judged by,
    /// with the outcome of `document`.
    async fn admitted(document: &Value) -> Result<(), RegistrationError> {
        let admission = RegistrationAdmission::new(offline_engine(), geometry_limits());
        let context = admit_user_context(admission.engine(), SubmittedContext::from(ContextSpec::none()))
            .await
            .expect("the core context is admitted");
        admission.admit(body(document), &context).await.map(drop)
    }

    /// Table 5.2.9-1 gives a registration at least one `information` entry.
    #[tokio::test]
    async fn the_create_admission_refuses_a_registration_without_information_with_no_store_behind_it() {
        let refused = admitted(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:storeless",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": []
        }))
        .await;
        assert!(matches!(refused, Err(RegistrationError::Validation(_))), "{refused:?}");
    }

    #[tokio::test]
    async fn the_create_admission_admits_a_valid_registration_with_no_store_behind_it() {
        admitted(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:storeless",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}]
        }))
        .await
        .expect("a valid registration is admitted");
    }
}
