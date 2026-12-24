//! No write names an Attribute by a member only an answer carries.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    partial_outcome::reported,
    problem::problem,
    report_matcher::batch_error,
    unchecked_document::from_rendered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        BatchOperationResult,
        UncheckedDocument,
        headers::Accept,
        operation::{AppendAttributes, BatchCreate, CreateEntity, CreateOrUpdateTemporalEvolution, MergeEntity},
    },
    model::{Entity, EntityFragment, ErrorType, Lossless, NgsiLdMediaType, RawJson, evolution::TemporalEntity},
};

/// The names an answer or a notification gives the members of an Attribute, which the core @context defines.
const NAMES: [&str; 3] = ["lang", "previousValue", "previousObject"];

/// Pins: an Attribute named `lang`, `previousValue` or `previousObject` is refused as `BadRequestData` by Create Entity,
/// Append Attributes, Merge Entity and Create Temporal Evolution, and by Batch Entity Creation against its Entity; no
/// Entity is created or changed
/// Clause: 4.5.1, 4.15, 5.2.5, 5.2.6, 5.5.4, annex B
/// Recorded: clause 4.5.1 has the terms the Core Context defines as non-reified Properties never used as Attribute names
#[gtest]
#[tokio::test]
async fn n_cmn_val_9870_no_write_names_an_attribute_by_a_member_only_an_answer_carries() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let sign_type = namespace.entity_type("Sign")?;
    let value: RawJson = r#"{"type": "Property", "value": "nl"}"#.parse()?;
    let dated: RawJson = r#"[{"type": "Property", "value": "nl", "observedAt": "2026-01-01T00:00:00Z"}]"#.parse()?;
    let refused = || problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData);
    let fragment = EntityFragment::builder().build()?;
    for name in NAMES {
        let held = Entity::builder()
            .id(namespace.urn("Sign", format!("{name}-held"))?)
            .entity_type(sign_type.clone())
            .property("height", 1)
            .build()?;
        broker.entities().create(&held).send().await?;
        // The model refuses the name of an Attribute the core @context defines, so the member is written as text.
        let named = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member(name, &value);
        let requests = [
            broker.unchecked(&MergeEntity::builder().id(&held.id).fragment(&fragment).build())?,
            broker.unchecked(&AppendAttributes::builder().id(&held.id).fragment(&fragment).build())?,
        ];
        for request in requests {
            expect_that!(&broker.send_unchecked(request.document(&named)).await, refused(), "{name}");
        }
        let retrieved = reader.entities().retrieve(&held.id).send().await?;
        expect_that!(retrieved.body(), has_attribute("height", property().value(1)), "{name}");
        expect_that!(retrieved.body(), lacks_attribute(name), "{name}");

        let created = Entity::builder()
            .id(namespace.urn("Sign", format!("{name}-created"))?)
            .entity_type(sign_type.clone())
            .build()?;
        let document = UncheckedDocument::from_entity(&created, Lossless::Normalized).set_member(name, &value);
        let request = broker.unchecked(&CreateEntity::builder().entity(&created).build())?.document(&document);
        expect_that!(&broker.send_unchecked(request).await, refused(), "{name}");

        let batch = [created];
        let request = broker.unchecked(&BatchCreate::builder().entities(&batch).build())?.documents(&[document]);
        let report: BatchOperationResult = reported(broker.send_unchecked(request).await)?;
        expect_that!(&report.success, is_empty(), "{name}");
        expect_that!(
            &report.errors,
            elements_are![batch_error().entity(&batch[0].id).problem(ErrorType::BadRequestData)],
            "{name}"
        );
        let answer = reader.with_responses().entities().retrieve(&batch[0].id).send().await;
        expect_that!(&answer, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound), "{name}");

        let evolution = TemporalEntity::builder()
            .id(namespace.urn("Sign", format!("{name}-evolution"))?)
            .entity_type(sign_type.clone())
            .build()?;
        let document = from_rendered(&evolution.render(Lossless::Normalized))?.set_member(name, &dated);
        let request = broker
            .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
            .document(&document);
        expect_that!(&broker.send_unchecked(request).await, refused(), "{name}");
    }
    Ok(())
}
