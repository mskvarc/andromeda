//! An error detail names an attribute by its fully qualified name.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    vocabulary::Vocabulary,
    wire::content_media_type,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{APPLICATION_JSON, AttributeName, Entity, ErrorType};

/// Pins: Delete Attribute of `humidity`, a term a user @context in the Link header maps to a vocabulary IRI and the
/// Entity lacks, answers 404 `ResourceNotFound` as application/json with a detail naming the attribute by that IRI
/// Clause: 6.3.6, 6.3.3, 5.6.5.4, 6.7.3.2
#[gtest]
#[tokio::test]
async fn n_cmn_err_9006_an_error_detail_names_an_attribute_by_its_fully_qualified_name() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vocabulary = Vocabulary::register(&broker, &namespace, &["temperature", "humidity"]).await?;
    let client = broker.with_context(vocabulary.context())?;
    let building_id = namespace.urn("Building", 1)?;
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property("temperature", 21)
        .build()?;
    client.entities().create(&building).send().await?.done()?;
    let humidity = "humidity".parse::<AttributeName>()?;
    let answer = client.with_responses().entities().delete_attribute(&building_id, &humidity).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound).with_detail_containing(&namespace.expanded_term("humidity")?)
    );
    expect_that!(answer.answered_headers().and_then(content_media_type), some(eq(&APPLICATION_JSON)));
    Ok(())
}
