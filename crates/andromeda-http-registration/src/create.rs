//! HTTP handling for Create Context Source Registration (clause 5.9.2).

use crate::{error::RegistrationResultExt, state::RegistrationTenantStateOrCreate};
use andromeda_http_extraction::{
    jsonld::JsonLd,
    query::ValidatedQuery,
    resource_location::{ResourceCollection, ResourceLocator},
    submitted_body::SubmittedBody,
};
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::user_context_admission::{SubmittedContext, admit_user_context};
use andromeda_ngsi_ld_request::empty::EmptyParams;
use andromeda_registration::{
    registration_admission::{AdmittedRegistration, RegistrationAdmission},
    registration_body::RegistrationBody,
};
use axum::{
    extract::OriginalUri,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};

/// Run every validation Create Context Source Registration runs before it
/// reads or writes the store, with `admission`: the user `@context`, the body
/// read under it, and the validation of the registration it describes.
///
/// # Errors
///
/// Returns the refusal of the context, of the body, or of the registration.
async fn admitted_create(
    admission: &RegistrationAdmission,
    body: SubmittedBody<RegistrationBody>,
    context: SubmittedContext,
    uri: &Uri,
) -> Result<AdmittedRegistration, ProblemResponse> {
    let context = admit_user_context(admission.engine(), context).await.with_registration_instance(uri)?;
    let body = body.admitted(&context).await?;
    admission.admit(body, &context).await.with_registration_instance(uri)
}

/// Create Context Source Registration (clause 5.9.2): answers 201 with the
/// new registration's `Location`, creating the tenant when it does not exist
/// once the request is admitted.
pub(crate) async fn create(
    // Clause 6.3.20: the operation defines no parameter, so any is an
    // `InvalidRequest`; it is read first, before the tenant is resolved.
    ValidatedQuery(EmptyParams {}): ValidatedQuery<EmptyParams>,
    tenant: RegistrationTenantStateOrCreate,
    OriginalUri(uri): OriginalUri,
    locator: ResourceLocator,
    JsonLd { body, context }: JsonLd<RegistrationBody>,
) -> Result<Response, ProblemResponse> {
    let state = tenant
        .admitted(async |admission| admitted_create(admission, body.clone(), context.clone(), &uri).await.map(drop))
        .await?;
    let admitted = admitted_create(state.registrations.admission(), body, context, &uri).await?;
    let identifier = state.registrations.create(admitted).await.with_registration_instance(&uri)?;
    Ok(locator.locate(StatusCode::CREATED.into_response(), ResourceCollection::ContextSourceRegistrations, &identifier))
}
