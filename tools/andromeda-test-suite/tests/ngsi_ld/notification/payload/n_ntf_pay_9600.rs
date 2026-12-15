//! A notification under a subscription context with a default language holds the Core Strings bare.

use andromeda_test_suite::{
    body_json::json_equals,
    body_pattern::BodyPattern,
    broker,
    data_integrity_proof::proof_value,
    json_literal_contexts::{Route, Terms, stored_context},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use ngsi_ld::{
    model::{DateTime, Entity, NgsiLdMediaType, Proof, Property, Representation},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use sonic_rs::json;

/// Pins: three Subscriptions to the creation of a type, notified as `application/json` in the normalized, concise and
/// simplified formats under a `jsonldContext` stored with `"@language": "fr"`, are notified of an Entity created with
/// the `scope` `/Madrid`, a Property whose `unitCode` is `CEL` and a Property holding `"plain"`, and of an Entity whose
/// Property carries an `ngsildproof` sealing it; each notification holds the `scope`, the `unitCode` and the
/// `entityIdSealed` as bare strings wherever its format keeps them, and the Property value `"plain"` as the value object
/// `{"@value": "plain"}`, which shows it compacted under the subscription's @context
/// Clause: 4.5.2.2, 4.6.4, 4.18, 5.8.1.4, 5.5.7, Table 5.2.4-1, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
/// Recorded: a notification is compacted under the subscription's @context, whose default language keeps an untagged
/// Property value a value object (JSON-LD 1.1 API section 6.3.2). `scope`, `unitCode` and `entityIdSealed` are Strings
/// (Tables 5.2.4-1 and 5.2.5-1, clause 4.5.2.2), which Andromeda notifies as JSON strings under every @context.
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9600_a_notification_under_a_context_with_a_default_language_holds_the_core_strings_bare() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let entity_type = namespace.entity_type("Thermometer")?;
    let formats = [
        (Representation::Normalized, "normalized"),
        (Representation::Concise, "concise"),
        (Representation::Simplified, "simplified"),
    ];
    let mut subscriptions = Vec::new();
    for (format, endpoint) in formats {
        let subscription_id = namespace.subscription_id(endpoint)?;
        let subscription = Subscription::builder()
            .id(subscription_id.clone())
            .entities([entity_type.as_str()])
            .notification_triggers([NotificationTrigger::EntityCreated])
            .notification(
                NotificationParams::builder(Endpoint::builder(sink.endpoint(endpoint)?).accept(NgsiLdMediaType::Json).build()?)
                    .format(format)
                    .build()?,
            )
            .maybe_jsonld_context(Some(french.url.clone()))
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        subscriptions.push(subscription_id);
    }
    let observed = "2022-08-09T18:25:02Z".parse::<DateTime>()?;
    let plain_id = namespace.urn("Thermometer", "plain")?;
    let plain = Entity::builder()
        .id(plain_id.clone())
        .entity_type(entity_type.clone())
        .scope("/Madrid")
        .property("temperature", Property::builder(21).unit_code(UnitCode::Cel))
        .property("label", Property::builder("plain").observed_at(observed))
        .build()?;
    broker.entities().create(&plain).send().await?.done()?;
    let sealed_id = namespace.urn("Thermometer", "sealed")?;
    let proof = Proof::builder(proof_value())
        .entity_id_sealed(sealed_id.as_str())
        .entity_type_sealed(entity_type.as_str())
        .build()?;
    let sealed = Entity::builder()
        .id(sealed_id.clone())
        .entity_type(entity_type.clone())
        .property("temperature", Property::builder(21).proof(proof))
        .build()?;
    broker.entities().create(&sealed).send().await?.done()?;
    for (format, endpoint) in formats {
        let of_plain = sink
            .wait_for_at_least_where(endpoint, &[BodyPattern::Contains(plain_id.to_string())], 1)
            .await?;
        let body = &of_plain.first().or_fail()?.body;
        expect_that!(body, json_equals("$.data[0].scope", "/Madrid"), "{endpoint}");
        let of_sealed = sink
            .wait_for_at_least_where(endpoint, &[BodyPattern::Contains(sealed_id.to_string())], 1)
            .await?;
        let sealed_body = &of_sealed.first().or_fail()?.body;
        if format == Representation::Simplified {
            expect_that!(body, json_equals("$.data[0].label", json!({"@value": "plain"})), "{endpoint}");
            continue;
        }
        expect_that!(body, json_equals("$.data[0].temperature.unitCode", "CEL"), "{endpoint}");
        expect_that!(body, json_equals("$.data[0].label.value", json!({"@value": "plain"})), "{endpoint}");
        expect_that!(
            sealed_body,
            json_equals("$.data[0].temperature.ngsildproof.entityIdSealed", sealed_id.as_str()),
            "{endpoint}"
        );
    }
    for subscription_id in &subscriptions {
        broker.subscriptions().delete(subscription_id).send().await?;
    }
    Ok(())
}
