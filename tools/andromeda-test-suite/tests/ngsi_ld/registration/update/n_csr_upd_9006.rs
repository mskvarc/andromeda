//! An update declaring merge patch json is applied as json.

use andromeda_test_suite::{broker, cleanup::Cleanup, context_source::ContextSource, namespace::Namespace, problem::answered, wire::content_type};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        headers::{Accept, ContentType},
        operation::UpdateRegistration,
    },
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// Pins: Update Context Source Registration declaring application/merge-patch+json with a Fragment setting a new
/// description answers 204, and the registration then reads back with that description
/// Clause: 6.3.4, 5.9.3, 6.9.3.2
#[gtest]
#[tokio::test]
async fn n_csr_upd_9006_an_update_declaring_merge_patch_json_is_applied_as_json() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let registration_id = namespace.registration_id(1)?;
    let building_type = namespace.entity_type("Building")?;
    let building_id = namespace.urn("Building", 1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .description("before")
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(building_type).with_id(building_id)])
            .build()?])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let fragment = RegistrationFragment::builder().description("after").build()?;
    // No typed operation sends application/merge-patch+json, so the typed update goes out under that media type.
    let request = content_type(
        broker.unchecked(&UpdateRegistration {
            id: &registration_id,
            fragment: &fragment,
        })?,
        &ContentType::MergePatch.media_type(),
    )?;
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, answered(StatusCode::NO_CONTENT));
    let updated = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(updated.description(), some(eq("after")));
    Ok(())
}
