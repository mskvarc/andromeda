//! An update result names its attributes by their fully qualified names.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, partial_outcome::PartialSuccess, vocabulary::Vocabulary, wire::content_media_type};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::Overwrite,
    model::{APPLICATION_JSON, Entity, EntityFragment},
};

/// Pins: Append Attributes with `options=noOverwrite` of `temperature`, which the Entity has, and `humidity`, which it
/// lacks, both terms a user @context in the Link header maps to vocabulary IRIs, answers 207 as application/json with
/// an `UpdateResult` whose `updated` holds only the IRI of `humidity` and whose one `notUpdated` entry names the IRI of
/// `temperature`
/// Clause: 6.3.6, 5.6.3.4, 6.6.3.1, 5.2.18, 5.2.19
#[gtest]
#[tokio::test]
async fn n_cmn_err_9007_an_update_result_names_its_attributes_by_their_fully_qualified_names() -> Result<()> {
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
    let fragment = EntityFragment::builder().property("temperature", 22).property("humidity", 40).build()?;
    let received = client
        .with_responses()
        .entities()
        .append_attributes(&building_id, &fragment)
        .overwrite(Overwrite::Keep)
        .send()
        .await?;
    expect_that!(received.status, eq(StatusCode::MULTI_STATUS));
    expect_that!(content_media_type(received.head.headers()), some(eq(&APPLICATION_JSON)));
    let report = received.outcome.partial()?;
    let updated: Vec<String> = report.updated.iter().map(ToString::to_string).collect();
    expect_that!(updated, elements_are![eq(&namespace.expanded_term("humidity")?)]);
    let not_updated: Vec<String> = report.not_updated.iter().map(|details| details.attribute_name.to_string()).collect();
    expect_that!(not_updated, elements_are![eq(&namespace.expanded_term("temperature")?)]);
    Ok(())
}
