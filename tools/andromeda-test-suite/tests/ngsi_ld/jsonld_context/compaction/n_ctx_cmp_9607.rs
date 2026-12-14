//! The members of a geometry string are named by the @context as those of its object are.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    geometry_strings::{Written, create_with_geometry, expect_geometry_everywhere, gate},
    hosted_context::HostedContext,
    json_literal_probes::Probe,
    namespace::Namespace,
    notification_sink::NotificationSink,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType, Representation},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use sonic_rs::JsonValueMutTrait;

/// Pins: under a stored @context that maps the foreign member `survey` to an IRI of the test's vocabulary, two
/// Entities whose `GeoProperty` holds a Polygon with a `bbox`, the foreign members `title`, `survey` (an object) and
/// `tags` (an array) and an `id`, written as the object and as its clause 4.7.2 string, each observed, answer 201;
/// Subscriptions to each Entity type created under that @context and under the Core @context are notified of each
/// creation; and Retrieve Entity, Query Entities, Retrieve Temporal Evolution and Query Temporal Evolution in every
/// representation each offers, each query by GET and by POST, Retrieve Entity and Query Entities in the `GeoJSON`
/// representation, and the notifications answer both geometries alike: under that @context as written, and under the
/// Core @context with `survey` named by its IRI and every other member as written
/// Clause: 4.7.2, 5.5.7, 5.8.1, IETF RFC 7946 sections 5 and 6.1, JSON-LD 1.1 expansion and compaction algorithms
///
/// A foreign member is held by the IRI its name expands to under the @context of the write, and each answer names it
/// by compacting that IRI under the @context of the read; the Core @context defines no term for it.
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9607_the_members_of_a_geometry_string_are_named_by_the_context_as_those_of_its_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let footprint = namespace.suffixed("footprint");
    let survey = namespace.expanded_term("survey")?;
    let context = Context::Single(ContextEntry::Inline(format!(r#"{{"survey": "{survey}"}}"#).parse::<InlineContext>()?));
    let stored = HostedContext::add(&broker, &context).await?;
    let user = broker
        .with_context(Context::Single(stored.entry()?))?
        .with_accept(Accept::new(NgsiLdMediaType::Json));
    let core = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let written_gate = gate(&namespace)?;
    let mut core_gate = written_gate.clone();
    let members = core_gate.as_object_mut().or_fail()?;
    let surveyed = members.remove(&"survey").or_fail()?;
    members.insert(&survey, surveyed);
    let writes = [Written::Object, Written::Text];
    let mut subscriptions = Vec::new();
    for index in 0..writes.len() {
        let probe = Probe::numbered(&namespace, index)?;
        for (reader, label) in [(&user, "user"), (&core, "core")] {
            let endpoint = format!("{label}-{index}");
            let id = namespace.subscription_id(&endpoint)?;
            let subscription = Subscription::builder()
                .id(id.clone())
                .entities([probe.entity_type.as_str()])
                .notification(
                    NotificationParams::builder(Endpoint::builder(sink.endpoint(&endpoint)?).accept(NgsiLdMediaType::Json).build()?)
                        .format(Representation::Normalized)
                        .build()?,
                )
                .build()?;
            reader.subscriptions().create(&subscription).send().await?;
            subscriptions.push((reader, id));
        }
    }
    for (index, written) in writes.into_iter().enumerate() {
        let probe = Probe::numbered(&namespace, index)?;
        create_with_geometry(&user, &probe, &footprint, &written_gate, written).await?;
        expect_geometry_everywhere(&user, &probe, &footprint, &written_gate, &format!("{written:?} under the user @context")).await?;
        expect_geometry_everywhere(&core, &probe, &footprint, &core_gate, &format!("{written:?} under the Core @context")).await?;
        for (label, expected) in [("user", &written_gate), ("core", &core_gate)] {
            let endpoint = format!("{label}-{index}");
            let notifications = sink.wait_for_at_least(endpoint.as_str(), 1).await?;
            let body = &notifications.first().or_fail()?.body;
            expect_that!(body, json_equals(&format!("$.data[0].{footprint}.value"), expected), "{written:?}, {label}");
        }
    }
    for (reader, id) in &subscriptions {
        reader.subscriptions().delete(id).send().await?;
    }
    Ok(())
}
