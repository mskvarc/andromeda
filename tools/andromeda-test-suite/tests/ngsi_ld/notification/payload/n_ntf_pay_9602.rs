//! A notification with a language filter under a jsonldContext with a default language or direction carries strings.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    json_literal_contexts::{Route, Terms, stored_context},
    namespace::Namespace,
    notification_sink::NotificationSink,
    nth::nth,
    street_languages::{DEFAULTS, ENGLISH, StreetBuilding},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Lossless, NgsiLdMediaType, Representation},
    query::language_filter::LanguageFilter,
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// The sink endpoint of the Subscription notified under `terms`.
const fn endpoint(terms: Terms) -> &'static str {
    match terms {
        Terms::Language => "language",
        Terms::Direction => "direction",
        Terms::None | Terms::Settings | Terms::SettingsSet | Terms::HasValue | Terms::SetAliases | Terms::LanguageValueAlias => "other",
    }
}

/// Pins: a Subscription to the creation of a type with lang "en", notified as `application/json` in the normalized
/// format under a `jsonldContext` stored with `"@language": "fr"`, and one under a `jsonldContext` stored with
/// `"@direction": "rtl"`, are each notified of a Building whose `street` `LanguageProperty` holds fr "Grand Place" and
/// en "Great Square" with `street` as a Property with the JSON strings value "Great Square" and lang "en"
/// Clause: 4.15, 5.2.12, 5.8.1.4, 5.8.6
/// Recorded: Table 5.2.12-1 applies the Subscription's lang as the language filter of clause 4.15, which answers a
/// string; a notification is compacted under the Subscription's @context, whose default language or direction would
/// write an untyped `value` or `lang` as a value object (JSON-LD 1.1 API section 6.3.2)
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9602_a_language_filtered_notification_under_a_default_language_or_direction_carries_strings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let entity_type = namespace.entity_type("Building")?;
    let mut subscriptions = Vec::new();
    for terms in DEFAULTS {
        let context = stored_context(&broker, &namespace, Route::Walk, terms).await?;
        let subscription_id = namespace.subscription_id(endpoint(terms))?;
        let subscription = Subscription::builder()
            .id(subscription_id.clone())
            .entities([entity_type.as_str()])
            .notification_triggers([NotificationTrigger::EntityCreated])
            .lang("en".parse::<LanguageFilter>()?)
            .notification(
                NotificationParams::builder(Endpoint::builder(sink.endpoint(endpoint(terms))?).accept(NgsiLdMediaType::Json).build()?)
                    .format(Representation::Normalized)
                    .build()?,
            )
            .maybe_jsonld_context(Some(context.url.clone()))
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        subscriptions.push(subscription_id);
    }
    let building = StreetBuilding::create(&broker, &namespace, "1", None).await?;
    for terms in DEFAULTS {
        let notified = sink.wait_for(endpoint(terms), 1).await?;
        let notification = notified.entities(Lossless::Normalized)?;
        expect_that!(
            notification.data().as_slice(),
            nth(0, all!(has_id(&building.id), has_attribute("street", property().value(ENGLISH).lang("en")))),
            "{terms:?}"
        );
    }
    for subscription_id in &subscriptions {
        broker.subscriptions().delete(subscription_id).send().await?;
    }
    Ok(())
}
