//! An undefined parameter is invalid request.

use andromeda_test_suite::{broker, hosted_context::HostedContext, namespace::Namespace, problem::problem, wire::request_to};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, ContextEntry, ErrorType, InlineContext},
};

/// Pins: Serve @context, List @contexts and Delete @context carrying the parameter bogus answer 400 `InvalidRequest`,
/// and the refused delete removes nothing
/// Clause: 6.3.20, 5.13.3.4, 5.13.4.4, 5.13.5.4
/// Recorded: clause 6.3.20 says a parameter the operation does not define "should" be refused as `InvalidRequest`;
/// Andromeda refuses it on every @context operation
#[gtest]
#[tokio::test]
async fn o_ctx_srv_0021_an_undefined_parameter_is_invalid_request() -> Result<()> {
    let namespace = Namespace::fresh();
    let front = broker::front()?;
    let context = Context::Single(ContextEntry::Inline(
        format!(r#"{{"Spot": "https://test.andromeda/{namespace}/Spot"}}"#).parse::<InlineContext>()?,
    ));
    let ctx = HostedContext::add(&front, &context).await?;
    let segment = ctx.url.path_segments().and_then(Iterator::last).or_fail()?.to_owned();
    // The parameter is one no operation defines, so each refused request is sent to the path as written.
    for (method, path) in [
        (Method::GET, format!("jsonldContexts/{segment}?bogus=1")),
        (Method::GET, "jsonldContexts?bogus=1".to_owned()),
        (Method::DELETE, format!("jsonldContexts/{segment}?bogus=1")),
    ] {
        let answer = front.send_unchecked(request_to(&front, method, &path)?).await;
        expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    }
    front.with_accept(Accept::any()).contexts().serve(&ctx.id).send().await?;
    Ok(())
}
