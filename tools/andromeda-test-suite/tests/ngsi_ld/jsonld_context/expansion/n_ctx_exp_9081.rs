//! A relative identifier under a body base is refused by every write.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    broker::{self, BrokerClient},
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    relative_creation::{ENTITY_ID_DETAIL, OBJECT_DETAIL},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        ContextDelivery,
        UncheckedDocument,
        UncheckedRequest,
        headers::Accept,
        operation::{AppendAttributes, BatchCreate, CreateOrUpdateTemporalEvolution, MergeEntity, ReplaceEntity},
    },
    model::{EntityFragment, ErrorType, Lossless, NgsiLdMediaType, RawJson, evolution::TemporalEntity},
};

/// The detail of the refusal of a Batch Entity Creation whose one Entity has a relative `id`.
const BATCH_CREATE_DETAIL: &str = "the 'id' of batch item 0 is not a URI: invalid URI: not a valid URN, URL or IRI";

/// Requires `request`, sent through `client`, to be answered 400 `BadRequestData` with `detail`.
async fn expect_refused(client: &BrokerClient, request: UncheckedRequest, detail: &str, label: &str) {
    expect_that!(
        &client.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(detail),
        "{label}"
    );
}

/// Pins: Append Attributes and Merge Entity with a relative `object` `e9`, Replace Entity with the relative `id` `e1`,
/// Create or Update Temporal Evolution with the relative `id` `e9` and Batch Entity Creation of one Entity with the
/// relative `id` `e9`, each under a body @context `[{"@base": <base>}, core]`, answer 400 `BadRequestData`, and
/// Retrieve Entity of the shared entity answers 200 with `owner.object` unchanged
/// Clause: 5.5.4, 5.6.3, 5.6.7, 5.6.11, 5.6.17, 5.6.18
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9081_a_relative_identifier_under_a_body_base_is_refused_by_every_write() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let owner: RawJson = r#"{"type": "Relationship", "object": "e9"}"#.parse()?;
    let fragment = EntityFragment::builder().build()?;
    let owned = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("owner", &owner);
    let request = body_context
        .unchecked(&AppendAttributes::builder().id(&ids.e1).fragment(&fragment).build())?
        .document(&owned);
    expect_refused(&body_context, request, OBJECT_DETAIL, "Append Attributes").await;
    let request = body_context
        .unchecked(&MergeEntity::builder().id(&ids.e1).fragment(&fragment).build())?
        .document(&owned);
    expect_refused(&body_context, request, OBJECT_DETAIL, "Merge Entity").await;
    let replacement = ids.bare_entity()?;
    let replacing = UncheckedDocument::from_entity(&replacement, Lossless::Normalized).set_text("id", "e1");
    let request = body_context
        .unchecked(&ReplaceEntity::builder().entity(&replacement).build())?
        .document(&replacing);
    expect_refused(&body_context, request, ENTITY_ID_DETAIL, "Replace Entity").await;
    let evolution = TemporalEntity::builder().id(ids.e1.clone()).entity_type(ids.entity_type.clone()).build()?;
    let evolving = UncheckedDocument::try_from(evolution.render(Lossless::Normalized))?.set_text("id", "e9");
    let request = body_context
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
        .document(&evolving);
    expect_refused(&body_context, request, ENTITY_ID_DETAIL, "Create or Update Temporal Evolution").await;
    let entities = [ids.bare_entity()?];
    let batching = UncheckedDocument::from_entity(&entities[0], Lossless::Normalized).set_text("id", "e9");
    let request = body_context
        .unchecked(&BatchCreate::builder().entities(&entities).build())?
        .documents(&[batching]);
    expect_refused(&body_context, request, BATCH_CREATE_DETAIL, "Batch Entity Creation").await;
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&ids.e1)
        .send()
        .await?;
    ids.expect_entity(retrieved.body(), "the entity after the refusals");
    Ok(())
}
