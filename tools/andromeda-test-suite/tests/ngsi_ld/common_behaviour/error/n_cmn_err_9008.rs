//! A batch operation result names an attribute by its fully qualified name.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    namespace::Namespace,
    partial_outcome::reported,
    problem::answered,
    report_matcher::batch_error,
    vocabulary::Vocabulary,
    wire::content_media_type,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{BatchOperationResult, UncheckedDocument, operation::BatchCreate},
    model::{APPLICATION_JSON, Entity, ErrorType, Lossless, RawJson},
};

/// Pins: Batch Entity Create of one valid Entity and one whose `humidity`, a term a user @context in the Link header
/// maps to a vocabulary IRI, holds urn:ngsi-ld:null as its value answers 207 as application/json with a
/// `BatchOperationResult` whose one error is `BadRequestData` for the second Entity with a detail naming the attribute
/// by that IRI
/// Clause: 6.3.6, 5.5.4, 5.6.7.4, 6.14.3.1, 5.2.16, 5.2.17
#[gtest]
#[tokio::test]
async fn n_cmn_err_9008_a_batch_operation_result_names_an_attribute_by_its_fully_qualified_name() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vocabulary = Vocabulary::register(&broker, &namespace, &["temperature", "humidity"]).await?;
    let client = broker.with_context(vocabulary.context())?;
    let building_type = namespace.entity_type("Building")?;
    let written_id = namespace.urn("Building", "written")?;
    let refused_id = namespace.urn("Building", "refused")?;
    let written = Entity::builder()
        .id(written_id.clone())
        .entity_type(building_type.clone())
        .property("temperature", 21)
        .build()?;
    let refused = Entity::builder().id(refused_id.clone()).entity_type(building_type).build()?;
    // The model refuses the NGSI-LD Null as a value at humidity, so `humidity` is written as text.
    let humidity: RawJson = r#"{"type": "Property", "value": "urn:ngsi-ld:null"}"#.parse()?;
    let documents = [
        UncheckedDocument::from_entity(&written, Lossless::Normalized),
        UncheckedDocument::from_entity(&refused, Lossless::Normalized).set_member("humidity", &humidity),
    ];
    let entities = [written, refused];
    let request = client.unchecked(&BatchCreate::builder().entities(&entities).build())?.documents(&documents);
    let answer = client.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::MULTI_STATUS));
    expect_that!(answer.answered_headers().and_then(content_media_type), some(eq(&APPLICATION_JSON)));
    let report: BatchOperationResult = reported(answer)?;
    expect_that!(&report.success, elements_are![eq(&written_id)]);
    expect_that!(
        &report.errors,
        elements_are![
            batch_error()
                .entity(&refused_id)
                .problem(ErrorType::BadRequestData)
                .with_detail_containing(&namespace.expanded_term("humidity")?)
        ]
    );
    Ok(())
}
