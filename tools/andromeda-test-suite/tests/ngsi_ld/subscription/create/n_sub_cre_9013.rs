//! A cooldown or timeout that is not a positive number is bad request data.

use andromeda_test_suite::{
    broker,
    config::SuiteConfig,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateSubscription},
    model::{ErrorType, NgsiLdMediaType, RawJson},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Create Subscription with an endpoint cooldown or timeout of 0, 0.0, -1, -0.5 or the string "1.5" answers 400
/// `BadRequestData` and stores nothing
/// Clause: Table 5.2.15-1, 5.8.1.4
#[gtest]
#[tokio::test]
async fn n_sub_cre_9013_a_cooldown_or_timeout_that_is_not_a_positive_number_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let refused_type = namespace.entity_type("Building")?;
    for member in ["cooldown", "timeout"] {
        for (index, value) in ["0", "0.0", "-1", "-0.5", r#""1.5""#].into_iter().enumerate() {
            let subscription_id = namespace.subscription_id(format!("refused-{member}-{index}"))?;
            let subscription = Subscription::builder()
                .id(subscription_id.clone())
                .entities([refused_type.as_str()])
                .notification(NotificationParams::builder(Endpoint::builder(format!("{unreachable}/notify")).accept(NgsiLdMediaType::Json).build()?).build()?)
                .build()?;
            // The model refuses the value, so `notification` is written as text.
            let notification: RawJson =
                format!(r#"{{"endpoint": {{"uri": "{unreachable}/notify", "accept": "application/json", "{member}": {value}}}}}"#).parse()?;
            let document = UncheckedDocument::try_from(subscription.render())?.set_member("notification", &notification);
            let request = broker
                .unchecked(&CreateSubscription::builder().subscription(&subscription).build())?
                .document(&document);
            let answer = broker.send_unchecked(request).await;
            expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{member} {value}");
            let missing = broker
                .with_responses()
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .subscriptions()
                .retrieve(&subscription_id)
                .send()
                .await;
            expect_that!(&missing, answered(StatusCode::NOT_FOUND), "{member} {value}");
        }
    }
    Ok(())
}
