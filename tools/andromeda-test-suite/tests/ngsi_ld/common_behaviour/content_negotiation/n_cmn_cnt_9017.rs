//! Every put and patch without a length is 411 without a body.

use andromeda_test_suite::{broker_role::BrokerRole, namespace::Namespace, raw_http::send_bytes};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// Pins: every PUT and PATCH Table 6.2-1 defines (Replace Entity, Merge Entity, Update Attributes, Partial Attribute
/// Update, Replace Attribute, Update Subscription, Update Context Source Registration Subscription, Update Context
/// Source Registration, Update `EntityMap`, Update Snapshot and Modify Attribute instance) declaring application/json
/// and sending neither a body nor a Content-Length answers 411 with no body
/// Clause: 6.3.4, 6.3.2, 6.2
/// Recorded: clause 6.3.4 states the Content-Length check as a precondition of the request, so it holds whether or not
/// the target exists; the targets are well-formed identifiers that need not exist
#[gtest]
#[tokio::test]
async fn n_cmn_cnt_9017_every_put_and_patch_without_a_length_is_411_without_a_body() -> Result<()> {
    let namespace = Namespace::fresh();
    let vehicle_id = namespace.urn_text("Vehicle", 1);
    let instance_id = namespace.urn_text("Instance", 1);
    let requests = [
        (Method::PUT, format!("entities/{vehicle_id}")),
        (Method::PATCH, format!("entities/{vehicle_id}")),
        (Method::PATCH, format!("entities/{vehicle_id}/attrs")),
        (Method::PATCH, format!("entities/{vehicle_id}/attrs/speed")),
        (Method::PUT, format!("entities/{vehicle_id}/attrs/speed")),
        (Method::PATCH, format!("subscriptions/{}", namespace.urn_text("Subscription", 1))),
        (Method::PATCH, format!("csourceSubscriptions/{}", namespace.urn_text("Subscription", 2))),
        (
            Method::PATCH,
            format!("csourceRegistrations/{}", namespace.urn_text("ContextSourceRegistration", 1)),
        ),
        (Method::PATCH, format!("entityMaps/{}", namespace.urn_text("EntityMap", 1))),
        (Method::PATCH, format!("snapshots/{}", namespace.urn_text("Snapshot", 1))),
        (Method::PATCH, format!("temporal/entities/{vehicle_id}/attrs/speed/{instance_id}")),
    ];
    for (method, target) in requests {
        // Each request states neither a body nor a Content-Length, which the HTTP client completes with a zero length,
        // so it is written to the socket as is.
        let response = send_bytes(BrokerRole::Front, &method, &target, &[("Content-Type", "application/json")], b"").await?;
        expect_that!(response.status(), eq(StatusCode::LENGTH_REQUIRED), "{method} {target}");
        expect_that!(response.body().len(), eq(0), "{method} {target}");
    }
    Ok(())
}
