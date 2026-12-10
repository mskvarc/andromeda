//! A request past its deadline is an internal error without a context link.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    broker_role::BrokerRole,
    database_proxy::{DatabaseProxy, ProxiedServer},
    namespace::Namespace,
    problem::problem,
    wire::content_media_type,
};
use googletest::prelude::*;
use http::{StatusCode, header::LINK};
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{APPLICATION_JSON, ErrorType, NgsiLdMediaType},
};
use std::time::Duration;

/// How long the proxy holds every answer of the server. It stays below the broker's 1.9-second connection wait, so the
/// check of an idle connection before a statement completes, and above half the broker's two-second request deadline,
/// so that check and the statement after it outlast the deadline.
const ANSWER_DELAY: Duration = Duration::from_millis(1500);

/// Pins: a Query Entities still waiting on the broker's database two seconds after it arrived is answered 500 with an
/// `InternalError` problem document as application/json and with no Link header
/// Clause: 5.5.6, 6.3.2, 6.3.3, 6.3.6
/// Recorded: Andromeda-specific forcing, not v1.9.1: the request deadline (`request_limits.timeout`) is Andromeda's own
/// bound, which the test reaches by delaying every answer of the broker's PostgreSQL server
#[gtest]
#[tokio::test]
async fn a_cmn_err_9009_a_request_past_its_deadline_is_an_internal_error_without_a_context_link() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker_deadline = broker::client(BrokerRole::Deadline)?.with_accept(Accept::new(NgsiLdMediaType::Json));
    let proxy = DatabaseProxy::of(ProxiedServer::Deadline)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    // A prompt query leaves the tenant loaded and idle connections in its pools, so the delayed query waits on its
    // statements alone and not on a tenant load, which the broker answers 503 once its admission wait passes.
    let prompt = broker_deadline
        .entities()
        .query()
        .entity_type(&vehicle_type)
        .count(ResultsCount::Include)
        .send()
        .await?;
    expect_that!(prompt.total(), some(eq(0)));
    proxy.delay(ANSWER_DELAY).await?;
    let answer = broker_deadline.with_responses().entities().query().entity_type(&vehicle_type).send().await;
    proxy.end_delay().await?;
    expect_that!(
        &answer,
        problem(StatusCode::INTERNAL_SERVER_ERROR, ErrorType::InternalError).without_header(LINK)
    );
    expect_that!(answer.answered_headers().and_then(content_media_type), some(eq(&APPLICATION_JSON)));
    Ok(())
}
