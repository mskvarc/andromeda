//! An entityIdSealed written under a default language is stored as the identifier.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    data_integrity_proof::proof_value,
    json_literal_contexts::{Route, Terms, reader, stored_context},
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::RetrieveEntity,
    model::{Context, Entity, Lossless, Proof, Property},
};

/// Pins: an Entity created under a stored @context setting `"@language": "fr"`, whose Property carries an
/// `ngsildproof` with the Entity's identifier as `entityIdSealed`, answers 201, and Retrieve Entity under the Core
/// @context answers that `entityIdSealed` as the identifier
/// Clause: 4.5.2.2, 5.5.7
///
/// The `ngsildproof` scoped @context sets no default language, so the default of the user @context tags the bare seal
/// on expansion. The seal is the identifier of the sealed Entity, which carries no language, so it is stored as the
/// identifier alone.
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9602_an_entity_id_seal_written_under_a_default_language_is_stored_as_the_identifier() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let writer = broker.with_context(Context::Single(french.entry()?))?;
    let store_id = namespace.urn("Store", 1)?;
    let proof = Proof::builder(proof_value())
        .entity_id_sealed(store_id.as_str())
        .entity_type_sealed(namespace.suffixed("Store").as_str())
        .build()?;
    let store = Entity::builder()
        .id(store_id.clone())
        .entity_type(namespace.entity_type("Store")?)
        .property("address", Property::builder("Tiger Street 4").proof(proof))
        .build()?;
    writer.entities().create(&store).send().await?.done()?;
    let core = reader(&broker, &namespace, Route::Core, Terms::None).await?;
    let retrieve = RetrieveEntity::builder().id(&store_id).format(Lossless::Normalized).build();
    let answer = core.send_unchecked(core.unchecked(&retrieve)?).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(&answer.into_body(), json_equals("$.address.ngsildproof.entityIdSealed", store_id.to_string()));
    Ok(())
}
