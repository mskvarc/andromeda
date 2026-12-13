//! The validation a subscription create runs before it reads or writes the
//! store, for either kind of subscription.

use crate::error::SubscriptionResultExt;
use andromeda_http_extraction::submitted_body::SubmittedBody;
use andromeda_http_response::problem_response::ProblemResponse;
use andromeda_jsonld::user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context};
use andromeda_ngsi_ld_model::subscription_request::SubscriptionRequest;
use andromeda_subscription::{
    subscription_admission::{AdmittedSubscription, SubscriptionAdmission},
    variant::SubscriptionVariant,
};
use axum::http::Uri;

/// A subscription create the validation admitted.
pub(crate) struct AdmittedCreate {
    /// The user `@context` the request was admitted under.
    pub(crate) context: AdmittedContext,
    /// The body, validated, with its terms expanded.
    pub(crate) admitted: AdmittedSubscription,
}

/// Run every validation a subscription create runs before it reads or writes
/// the store, with `admission`: the user `@context`, the body read under it,
/// and the validation of the subscription it describes.
///
/// # Errors
///
/// Returns the refusal of the context, of the body, or of the subscription.
pub(crate) async fn admitted_create<V: SubscriptionVariant>(
    admission: &SubscriptionAdmission<V>,
    body: SubmittedBody<SubscriptionRequest>,
    context: SubmittedContext,
    uri: &Uri,
) -> Result<AdmittedCreate, ProblemResponse> {
    let context = admit_user_context(admission.engine(), context).await.with_subscription_instance(uri)?;
    let request = body.admitted(&context).await?;
    let admitted = admission.admit(request, &context).await.with_subscription_instance(uri)?;
    Ok(AdmittedCreate { context, admitted })
}
