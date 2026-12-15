//! Every whole-entity mutation records the durable subscription matches its own
//! live notification would produce (clause 5.8), proven without a live broker.
//!
//! The single merge (clause 5.6.17) and replace (clause 5.6.18) paths each
//! record one match carrying the precise instance transitions the mutation
//! made, never a coarse `entityUpdated`, and never one match per changed
//! attribute (clause 5.8.6). These tests commit each operation against the
//! shared recording harness and read the `subscription_matches` off the
//! [`AtomicWrite`](andromeda_context_commit::atomic_write::AtomicWrite) it
//! produced, so a whole-entity trigger fails here rather than only under an
//! HTTP-status integration test.

use crate::{
    admission_fixture::{admitted_context, admitted_entity},
    deletion_outline::DeletionWatchers,
    deletion_outline_fixture::ProbeAnswer,
    merge_options::MergeOptions,
    notification_recording_harness::{
        CATEGORY_IRI,
        CachedSubscription,
        NAME_IRI,
        assert_matches_share_their_snapshots,
        assert_single_match,
        core_context,
        entity_uri,
        live_target,
        probing_recording_service,
        recording_service,
        single_recorded_write,
    },
    write_kind::{MergeEntity, ReplaceEntity},
    write_target::WriteTarget,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_ngsi_ld_entity::reads::attribute_change::AttributeChangeKind;
use andromeda_ngsi_ld_model::{attribute::member_reading::MemberReading, entity::EntityPatch};
use sonic_rs::json;

/// Build an [`EntityPatch`] from a compact fixture payload; short-form terms
/// expand through the NGSI-LD default `@vocab` under the empty context.
fn patch<M: MemberReading>(payload: &sonic_rs::Value) -> EntityPatch<M> {
    sonic_rs::from_value(payload).expect("the fixture patch is a valid entity patch")
}

#[tokio::test]
async fn merge_records_an_attribute_updated_match() {
    let (service, recorded) = recording_service().await;
    let fragment = patch(&json!({"category": {"type": "Property", "value": "retail"}}));
    let admitted = admitted_entity::<MergeEntity>(&service, &fragment, &core_context()).await;
    service
        .merge(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            &fragment,
            admitted,
            &admitted_context(&service, &core_context()).await,
            MergeOptions::default(),
        )
        .await
        .expect("the merge lands");

    let write = single_recorded_write(&recorded);
    assert_single_match(&write, &[(AttributeChangeKind::Updated, CATEGORY_IRI)]);
}

#[tokio::test]
async fn merge_records_an_attribute_created_match() {
    let (service, recorded) = recording_service().await;
    let fragment = patch(&json!({"name": {"type": "Property", "value": "lobby"}}));
    let admitted = admitted_entity::<MergeEntity>(&service, &fragment, &core_context()).await;
    service
        .merge(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            &fragment,
            admitted,
            &admitted_context(&service, &core_context()).await,
            MergeOptions::default(),
        )
        .await
        .expect("the merge lands");

    let write = single_recorded_write(&recorded);
    assert_single_match(&write, &[(AttributeChangeKind::Created, NAME_IRI)]);
}

#[tokio::test]
async fn replace_entity_records_the_replacement_diff() {
    let (service, recorded) = recording_service().await;
    // The replacement omits `category`, so the diff against the stored Building
    // deletes it and creates `name` (clause 5.6.18): one match carrying both.
    let admitted = admitted_entity::<ReplaceEntity>(
        &service,
        &patch(&json!({"type": "Building", "name": {"type": "Property", "value": "lobby"}})),
        &core_context(),
    )
    .await;
    service
        .replace_entity(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::Unfenced)
        .await
        .expect("the replace lands");

    let write = single_recorded_write(&recorded);
    assert_single_match(
        &write,
        &[(AttributeChangeKind::Deleted, CATEGORY_IRI), (AttributeChangeKind::Created, NAME_IRI)],
    );
}

/// Clause 5.8.6 owes one change once to every subscription it matches, and
/// every one of those notifications describes the same states: they are built
/// once and shared, not copied per subscription.
#[tokio::test]
async fn every_match_of_one_change_shares_one_snapshot() {
    let observed = probing_recording_service(ProbeAnswer::Answers(DeletionWatchers::Possible), CachedSubscription::BuildingTwice).await;
    let fragment = patch(&json!({"category": {"type": "Property", "value": "retail"}}));
    let admitted = admitted_entity::<MergeEntity>(&observed.service, &fragment, &core_context()).await;
    let context = admitted_context(&observed.service, &core_context()).await;
    observed
        .service
        .merge(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            &fragment,
            admitted,
            &context,
            MergeOptions::default(),
        )
        .await
        .expect("the merge lands");

    assert_matches_share_their_snapshots(&single_recorded_write(&observed.recorded));
}
