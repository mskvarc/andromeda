//! A request sent again while the broker sheds it as backpressure: a 503 naming a delay in `Retry-After`, which a
//! broker answers a request with while the cold build of the tenant it names outlasts its admission deadline (ETSI GS
//! CIM 009 v1.9.1 clause 5.5.6 with IETF RFC 9110 section 10.2.3). Every other answer is the request's own and is
//! handed back at once.

use crate::{
    answered_status::AnsweredStatus,
    eventually::delivery_deadline,
    load_outcome::{LoadOutcome, RetryAfter},
};
use http::StatusCode;
use ngsi_ld::client::{ClientError, ReqwestError};
use tokio::time::{Instant, sleep};

/// Sends a request with `send`, and again after the delay its `Retry-After` names while the broker answers it 503
/// with one, until the delivery deadline; answers the first answer that is no such 503, or the last 503 once the
/// deadline has passed.
///
/// # Errors
///
/// Returns the error answer `send` received last, the request's own refusal or the 503 the deadline left.
pub async fn resent_while_paced<T>(mut send: impl AsyncFnMut() -> Result<T, ClientError<ReqwestError>>) -> Result<T, ClientError<ReqwestError>>
where
    Result<T, ClientError<ReqwestError>>: AnsweredStatus,
{
    let deadline = Instant::now() + delivery_deadline();
    loop {
        let answer = send().await;
        match LoadOutcome::of(&answer) {
            LoadOutcome::Answered {
                status: StatusCode::SERVICE_UNAVAILABLE,
                retry_after: Some(RetryAfter::Delay(delay)),
            } if Instant::now() < deadline => sleep(delay).await,
            LoadOutcome::Answered { .. } | LoadOutcome::Unanswered(_) => return answer,
        }
    }
}
