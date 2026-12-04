//! A JSON literal array written under an alias of the JSON carrier with a set container is stored as written.

use andromeda_test_suite::{
    body_json::json_equals,
    broker::{self, BrokerClient},
    core_context::core_entry,
    json_literal_contexts::{Route, Terms, inline_context, reader, stored_context},
    json_literal_probes::Probe,
    json_literal_reads::{Call, Form, Reading, Subject, read},
    namespace::Namespace,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, operation::CreateEntity},
    model::{Context, ContextEntry, Entity, Lossless, RawJson},
};

/// The arrays written under the alias of `hasJSON`.
const JSON_ARRAYS: [&str; 3] = [r#"[{"code": "a"}]"#, r#"[{"a": 1}, {"b": 2}]"#, "[]"];

/// Creates `probe` through `client` with the `json` of a `JsonProperty` written under the alias `p`, answered 201. The
/// aliased member is written as text because the typed model writes only the members the Core @context names.
async fn create(client: &BrokerClient, probe: &Probe, literal: &str) -> Result<()> {
    let entity = Entity::builder().id(probe.id.clone()).entity_type(probe.entity_type.clone()).build()?;
    let node = format!(r#"{{"type": "JsonProperty", "p": {literal}}}"#).parse::<RawJson>()?;
    let document = UncheckedDocument::from_entity(&entity, Lossless::Normalized).set_member(&probe.attribute, &node);
    let request = client.unchecked(&CreateEntity::builder().entity(&entity).build())?.document(&document);
    let created = client.send_unchecked(request).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "{literal}: {:?}", created.body());
    Ok(())
}

/// Pins: Create Entity with the `json` of a `JsonProperty` written under an alias of `hasJSON` typed `@json` with an
/// `@set` container as `[{"code": "a"}]`, `[{"a": 1}, {"b": 2}]` and `[]`, under a body @context and under a Link header
/// naming a stored @context, answers 201, and Retrieve Entity answers each array as written as the `json`, under the core
/// @context and under the aliasing @context
/// Clause: 4.5.24.2, 4.6.4, 5.5.7
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9089_a_json_array_written_under_an_alias_with_a_set_container_is_stored_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let in_body = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(inline_context(&namespace, Route::Walk, Terms::SetAliases)?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let stored = stored_context(&broker, &namespace, Route::Walk, Terms::SetAliases).await?;
    let by_link = broker.with_context(Context::Single(stored.entry()?))?;
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    let aliased = reader(&broker, &namespace, Route::Walk, Terms::SetAliases).await?;
    let retrieve = Reading {
        call: Call::Retrieve,
        form: Form::Normalized,
    };
    for (delivery, writer, offset) in [("body", &in_body, 0), ("link", &by_link, JSON_ARRAYS.len())] {
        for (index, literal) in JSON_ARRAYS.into_iter().enumerate() {
            let probe = Probe::numbered(&namespace, offset + index)?;
            create(writer, &probe, literal).await?;
            let expected = serde_json::from_str::<serde_json::Value>(literal)?;
            let path = retrieve.path(Subject::Json(&probe.attribute));
            let under_core = read(&core, &probe, retrieve).await?;
            expect_that!(&under_core, json_equals(&path, expected.clone()), "core, {delivery}, {literal}");
            let under_alias = read(&aliased, &probe, retrieve).await?;
            expect_that!(&under_alias, json_equals(&path, expected), "alias, {delivery}, {literal}");
        }
    }
    Ok(())
}
