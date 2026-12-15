//! An attribute-level write that changes nothing stores no write, so the
//! Entity keeps its `modifiedAt` (clause 4.8) and its Temporal Evolution
//! records nothing. An empty Fragment (clause 5.4) and a restatement of what
//! the Entity holds are both such writes.
//!
//! The fixture Building holds `category` = "office" with an `accuracy`
//! sub-Property.

use crate::{
    admission_fixture::{admitted_attribute, admitted_written},
    history_recording_assertions::{assert_observes_stored_instances, recorded_observation},
    notification_recording_harness::{
        ACCURACY_IRI,
        CATEGORY_IRI,
        attribute_name,
        core_context,
        entity_uri,
        live_target,
        recording_service,
        single_recorded_write,
    },
    write_kind::{AppendAttributes, PartialUpdateAttribute, ReplaceAttribute, UpdateAttributes},
    write_target::WriteTarget,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_ngsi_ld_entity::operation::selection::OverwritePolicy;
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use pretty_assertions::assert_eq;
use sonic_rs::json;

/// A no-overwrite append that appended nothing records no observation at all.
/// It changed nothing, so it stores no write either (clause 4.8 keeps the
/// entity's `modifiedAt`).
#[tokio::test]
async fn append_attrs_without_overwrite_that_appended_nothing_records_no_observation() {
    let (service, recorded) = recording_service().await;
    let admitted = admitted_written::<AppendAttributes>(&service, json!({"category": {"type": "Property", "value": "retail"}}), &core_context()).await;
    service
        .append_attrs(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            admitted,
            OverwritePolicy::Preserve,
            RegistrationFence::Unfenced,
        )
        .await
        .expect("the append lands");

    let writes = recorded.lock().expect("the recording buffer");
    assert!(
        writes.iter().all(|write| recorded_observation(write).is_none()),
        "the skipped value is not recorded"
    );
    assert!(writes.is_empty(), "an append that changed nothing stores no write");
}

/// An empty Attribute Fragment is an RFC 7396 patch naming nothing (clause
/// 5.4): the partial update lands and leaves the instance as it was.
#[tokio::test]
async fn partial_update_attr_with_an_empty_fragment_leaves_the_instance_as_it_was() {
    let (service, recorded) = recording_service().await;
    let attribute = attribute_name("category");
    let admitted = admitted_attribute::<PartialUpdateAttribute>(&service, &attribute, json!({}), &core_context()).await;
    service
        .partial_update_attr(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the empty fragment is admitted");

    let writes = recorded.lock().expect("the recording buffer");
    for write in writes.iter() {
        let stored = sonic_rs::to_string(&write.entity.record().expect("an entity record").state.as_ref())
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the state encodes");
        let category = &stored[0][CATEGORY_IRI][0];
        assert_eq!(category[properties::VALUE.as_str()][0]["@value"], json!("office"), "{stored}");
        assert_eq!(category[ACCURACY_IRI][0][properties::VALUE.as_str()][0]["@value"], json!("high"), "{stored}");
    }
}

/// Clauses 5.4, 5.5.8 and 5.6.4: an empty Attribute Fragment changes nothing,
/// so nothing is stored and the entity keeps its `modifiedAt` (clause 4.8).
#[tokio::test]
async fn partial_update_attr_with_an_empty_fragment_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let attribute = attribute_name("category");
    let admitted = admitted_attribute::<PartialUpdateAttribute>(&service, &attribute, json!({}), &core_context()).await;
    service
        .partial_update_attr(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the empty fragment is admitted");

    assert!(recorded.lock().expect("the recording buffer").is_empty(), "an empty fragment stores no write");
}

/// Clauses 5.4, 5.5.8 and 5.6.2: an empty Entity Fragment stores nothing on
/// Update Attributes and reports no attribute as updated.
#[tokio::test]
async fn update_attrs_with_an_empty_fragment_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let admitted = admitted_written::<UpdateAttributes>(&service, json!({}), &core_context()).await;
    let (requested, not_updated) = service
        .update_attrs(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the empty fragment is admitted");

    assert!(requested.is_empty() && not_updated.is_empty(), "{requested:?} {not_updated:?}");
    assert!(recorded.lock().expect("the recording buffer").is_empty(), "an empty fragment stores no write");
}

/// Clauses 5.4 and 5.6.3: an empty Entity Fragment stores nothing on Append
/// Attributes, with or without overwriting.
#[tokio::test]
async fn append_attrs_with_an_empty_fragment_stores_nothing() {
    for overwrite in [OverwritePolicy::Overwrite, OverwritePolicy::Preserve] {
        let (service, recorded) = recording_service().await;
        let admitted = admitted_written::<AppendAttributes>(&service, json!({}), &core_context()).await;
        service
            .append_attrs(
                &live_target(),
                WriteTarget::new(&entity_uri(), None),
                admitted,
                overwrite,
                RegistrationFence::Unfenced,
            )
            .await
            .expect("the empty fragment is admitted");

        assert!(
            recorded.lock().expect("the recording buffer").is_empty(),
            "{overwrite:?}: an empty fragment stores no write"
        );
    }
}

/// The fixture `category` restated whole: its value and its `accuracy`
/// sub-Property as the Building holds them.
fn restated_category() -> sonic_rs::Value {
    json!({"type": "Property", "value": "office", "accuracy": {"type": "Property", "value": "high"}})
}

/// Clauses 4.3.1, 4.8 and 5.8.6: Update Attributes restating the held
/// instance modifies nothing, so it stores no write.
#[tokio::test]
async fn update_attrs_restating_the_held_instance_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let admitted = admitted_written::<UpdateAttributes>(&service, json!({"category": restated_category()}), &core_context()).await;
    service
        .update_attrs(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the update lands");

    assert!(recorded.lock().expect("the recording buffer").is_empty(), "a restatement stores no write");
}

/// Clause 5.6.3.4 with overwriting: appending the held instance restated
/// modifies nothing, so it stores no write.
#[tokio::test]
async fn append_attrs_with_overwrite_restating_the_held_instance_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let admitted = admitted_written::<AppendAttributes>(&service, json!({"category": restated_category()}), &core_context()).await;
    service
        .append_attrs(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            admitted,
            OverwritePolicy::Overwrite,
            RegistrationFence::Unfenced,
        )
        .await
        .expect("the append lands");

    assert!(recorded.lock().expect("the recording buffer").is_empty(), "a restatement stores no write");
}

/// Clause 5.5.8: a partial update restating the held value leaves the
/// instance as it was, so it stores no write.
#[tokio::test]
async fn partial_update_attr_restating_the_held_value_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let attribute = attribute_name("category");
    let admitted = admitted_attribute::<PartialUpdateAttribute>(&service, &attribute, json!({"value": "office"}), &core_context()).await;
    service
        .partial_update_attr(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the partial update lands");

    assert!(recorded.lock().expect("the recording buffer").is_empty(), "a restatement stores no write");
}

/// `observedAt` is a member of the instance (clause 4.5.1): the held value
/// observed at an instant it did not carry is a modification and is recorded.
#[tokio::test]
async fn partial_update_attr_restating_the_held_value_at_a_new_observed_at_records_it() {
    let (service, recorded) = recording_service().await;
    let attribute = attribute_name("category");
    let admitted = admitted_attribute::<PartialUpdateAttribute>(
        &service,
        &attribute,
        json!({"value": "office", "observedAt": "2026-10-19T10:00:00Z"}),
        &core_context(),
    )
    .await;
    service
        .partial_update_attr(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the partial update lands");

    let write = single_recorded_write(&recorded);
    assert_observes_stored_instances(&write, &[CATEGORY_IRI]);
}

/// Clause 5.6.19.4: replacing the held instance with itself modifies nothing,
/// so it stores no write.
#[tokio::test]
async fn replace_attr_restating_the_held_instance_stores_nothing() {
    let (service, recorded) = recording_service().await;
    let attribute = attribute_name("category");
    let admitted = admitted_attribute::<ReplaceAttribute>(&service, &attribute, restated_category(), &core_context()).await;
    service
        .replace_attr(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the replace lands");

    assert!(recorded.lock().expect("the recording buffer").is_empty(), "a restatement stores no write");
}
