//! A Subscription whose thousand watched attributes are written under a term for `watchedAttributes` is created and
//! watches them.

use andromeda_test_suite::{broker, config::SuiteConfig, namespace::Namespace, problem::answered, written_json::ld_json_request_to};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeName, NgsiLdMediaType},
};

/// The watched attributes each Subscription names.
const WATCHED: usize = 1_000;

/// Pins: Create Subscription whose `watchedAttributes` are written under a term the body `@context` defines for
/// `watchedAttributes` typed `@vocab` with a `@set` container and name 1,000 attributes answers 201 and watches the
/// names written, and so does one whose 1,000 names are absolute IRIs written under a term typed `@id`, which the
/// JSON-LD processor reads before the body is decoded, holding them well within the entity value budget
/// Clause: 5.8.1, 5.5.7, 6.3.2
/// Recorded: a term typed `@vocab` with a `@set` container expands a value as `watchedAttributes` does; one typed
/// `@id` redefines it, and expands an absolute IRI as `watchedAttributes` does
#[gtest]
#[tokio::test]
async fn a_lim_pay_9038_a_thousand_watched_attributes_under_a_term_for_watched_attributes_are_created_and_watched() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let probe_type = namespace.entity_type("Probe")?;
    let endpoint = config.unreachable_origin().join("notify")?;
    let names = (0..WATCHED).map(|index| format!("watched{index}")).collect::<Vec<_>>();
    let iris = (0..WATCHED)
        .map(|index| format!("https://example.org/{namespace}/watched{index}"))
        .collect::<Vec<_>>();
    for (case, definition, watched) in [
        (
            "set term typed vocab",
            r#"{"@id":"https://uri.etsi.org/ngsi-ld/watchedAttributes","@type":"@vocab","@container":"@set"}"#,
            &names,
        ),
        (
            "term typed id",
            r#"{"@id":"https://uri.etsi.org/ngsi-ld/watchedAttributes","@type":"@id"}"#,
            &iris,
        ),
    ] {
        let subscription_id = namespace.subscription_id(case.replace(' ', "-"))?;
        let written = watched.iter().map(|name| format!(r#""{name}""#)).collect::<Vec<_>>().join(",");
        let body = format!(
            r#"{{"@context":[{{"w":{definition}}}],"id":"{subscription_id}","type":"Subscription","entities":[{{"type":"{probe_type}"}}],"notification":{{"endpoint":{{"uri":"{endpoint}"}}}},"w":[{written}]}}"#
        );
        let created = broker.send_unchecked(ld_json_request_to(&broker, Method::POST, "subscriptions", &body)?).await;
        expect_that!(&created, answered(StatusCode::CREATED), "{case}");
        let stored = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .subscriptions()
            .retrieve(&subscription_id)
            .send()
            .await?;
        let stored_names = stored.watched_attributes().iter().map(AttributeName::as_str).collect::<Vec<_>>();
        expect_that!(stored_names, eq(&watched.iter().map(String::as_str).collect::<Vec<_>>()), "{case}");
        broker.subscriptions().delete(&subscription_id).send().await?;
    }
    Ok(())
}
