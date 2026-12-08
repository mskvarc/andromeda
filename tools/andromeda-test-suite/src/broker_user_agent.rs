//! The `User-Agent` the broker names itself with on every request it sends.
//!
//! A request that names no `User-Agent` of its own leaves the broker as `andromeda/<version>` (IETF RFC 9110 section
//! 10.1.5), where `<version>` is the release the component report names as `v<version>`. The expectation is read from
//! the broker under test, so it follows the build and never a constant.

use crate::{
    broker::BrokerClient,
    component_report::{ComponentName, ComponentReportList},
    raw_call::{RawCallError, andromeda_call},
};
use http::{
    HeaderMap,
    HeaderValue,
    Method,
    StatusCode,
    header::{InvalidHeaderValue, USER_AGENT},
};

/// The product token the broker names itself with.
const PRODUCT: &str = "andromeda";

/// Why the broker's `User-Agent` could not be read.
#[derive(Debug, thiserror::Error)]
pub enum UserAgentError {
    /// The component report could not be requested.
    #[error(transparent)]
    Call(#[from] RawCallError),
    /// The broker did not answer the component report with 200.
    #[error("the component report answered {0}")]
    Status(StatusCode),
    /// The answer is not a component report list.
    #[error("the answer is not a component report list")]
    Report(#[from] serde_json::Error),
    /// The report names no broker component.
    #[error("the component report names no andromeda component")]
    NoBroker,
    /// The reported release does not start with `v`.
    #[error("the reported release does not start with v")]
    Release,
    /// The `User-Agent` built from the release is not a header value.
    #[error("the user agent is not a header value")]
    Value(#[from] InvalidHeaderValue),
}

/// The `User-Agent` of the release `release` names, as the component report spells it (`v<version>`).
///
/// # Errors
///
/// Returns [`UserAgentError::Release`] when `release` does not start with `v`, and [`UserAgentError::Value`] when the
/// result is not a header value.
pub fn of_release(release: &str) -> Result<HeaderValue, UserAgentError> {
    let version = release.strip_prefix('v').ok_or(UserAgentError::Release)?;
    Ok(HeaderValue::try_from(format!("{PRODUCT}/{version}"))?)
}

/// The `User-Agent` the broker `client` speaks to puts on its outbound requests, read from the release it reports at
/// `GET /ngsi-ld/andromeda/v1/version`.
///
/// # Errors
///
/// Returns [`UserAgentError`] when the report cannot be requested or read, or names no usable release.
pub async fn expected(client: &BrokerClient) -> Result<HeaderValue, UserAgentError> {
    let answer = andromeda_call(client, Method::GET, "version", &[], None).await?;
    if answer.status() != StatusCode::OK {
        return Err(UserAgentError::Status(answer.status()));
    }
    let report: ComponentReportList = serde_json::from_slice(answer.body())?;
    let broker = report.of(ComponentName::Andromeda).next().ok_or(UserAgentError::NoBroker)?;
    of_release(&broker.version)
}

/// Every `User-Agent` field value of `headers`, one for each field line, in the order the lines came: a request
/// carries exactly one when the list holds one value.
#[must_use]
pub fn recorded(headers: &HeaderMap) -> Vec<&HeaderValue> {
    headers.get_all(USER_AGENT).iter().collect()
}

#[cfg(test)]
mod tests {
    use crate::broker_user_agent::{UserAgentError, of_release, recorded};
    use googletest::prelude::*;
    use http::{HeaderMap, HeaderValue, header::USER_AGENT};

    #[gtest]
    fn a_release_names_the_user_agent_without_its_leading_v() -> Result<()> {
        verify_that!(of_release("v1.1.1")?, eq(HeaderValue::from_static("andromeda/1.1.1")))
    }

    #[gtest]
    fn a_release_without_the_leading_v_is_refused() {
        expect_that!(matches!(of_release("1.1.1"), Err(UserAgentError::Release)), eq(true));
    }

    #[gtest]
    fn every_user_agent_line_is_recorded_in_order() -> Result<()> {
        let mut headers = HeaderMap::new();
        headers.append(USER_AGENT, HeaderValue::from_static("first/1"));
        headers.append(USER_AGENT, HeaderValue::from_static("second/2"));
        let first = HeaderValue::from_static("first/1");
        let second = HeaderValue::from_static("second/2");
        verify_that!(recorded(&headers), elements_are![eq(&first), eq(&second)])
    }

    #[gtest]
    fn a_request_without_the_field_records_nothing() {
        expect_that!(recorded(&HeaderMap::new()), is_empty());
    }
}
