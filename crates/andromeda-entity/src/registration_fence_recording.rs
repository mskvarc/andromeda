//! Clause 4.3.6.3: the local part of a distributed write stores only what no
//! exclusive or redirect registration its forwarding chose claims, so every
//! commit of that part stands on the choice. Each write commits under the
//! fence it is handed, every commit of a batch included, and a write the
//! broker makes itself stands on none.

use crate::{
    admission_fixture::{admitted_batch, admitted_context, admitted_entity, admitted_written},
    merge_options::MergeOptions,
    notification_recording_harness::{ENTITY_ID, core_context, entity_uri, live_target, recording_service_counting_enqueued},
    recording_ports::RecordedCommits,
    side_effect::SideEffectPlacement,
    write_kind::{AppendAttributes, BatchUpdate, MergeEntity, ReplaceEntity},
    write_target::WriteTarget,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::operation::selection::OverwritePolicy;
use andromeda_ngsi_ld_model::{
    csource_change_revision::CsourceChangeRevision,
    entity::{Entity, EntityPatch},
};
use pretty_assertions::assert_eq;
use sonic_rs::json;

/// The fence a forwarding that read the registrations at revision 7 hands its
/// local part.
fn chosen_at_seven() -> RegistrationFence {
    RegistrationFence::AtRevision(CsourceChangeRevision::from(7))
}

/// The fence of every commit `recorded` saw, in commit order.
fn fences(recorded: &RecordedCommits) -> Vec<RegistrationFence> {
    recorded.fences.lock().expect("recording mutex is not poisoned").clone() // clone: the test owns the fences the recording keeps.
}

#[tokio::test]
async fn an_append_commits_under_the_fence_its_forwarding_chose() {
    let (service, recorded) = recording_service_counting_enqueued().await;
    let admitted = admitted_written::<AppendAttributes>(&service, json!({"category": {"type": "Property", "value": "retail"}}), &core_context()).await;
    service
        .append_attrs(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            admitted,
            OverwritePolicy::Overwrite,
            chosen_at_seven(),
        )
        .await
        .expect("the append lands");
    assert_eq!(fences(&recorded), [chosen_at_seven()]);
}

#[tokio::test]
async fn a_replacement_commits_under_the_fence_its_forwarding_chose() {
    let (service, recorded) = recording_service_counting_enqueued().await;
    let replacement: EntityPatch<_> =
        sonic_rs::from_value(&json!({"type": "Building", "category": {"type": "Property", "value": "retail"}})).expect("a replacement");
    let admitted = admitted_entity::<ReplaceEntity>(&service, &replacement, &core_context()).await;
    service
        .replace_entity(&live_target(), WriteTarget::new(&entity_uri(), None), admitted, RegistrationFence::NoneHeld)
        .await
        .expect("the replace lands");
    assert_eq!(fences(&recorded), [RegistrationFence::NoneHeld]);
}

#[tokio::test]
async fn a_merge_commits_under_the_fence_its_options_carry() {
    let (service, recorded) = recording_service_counting_enqueued().await;
    let fragment: EntityPatch<_> = sonic_rs::from_value(&json!({"category": {"type": "Property", "value": "retail"}})).expect("a merge fragment");
    let admitted = admitted_entity::<MergeEntity>(&service, &fragment, &core_context()).await;
    let options = MergeOptions {
        fence: chosen_at_seven(),
        ..MergeOptions::default()
    };
    service
        .merge(
            &live_target(),
            WriteTarget::new(&entity_uri(), None),
            &fragment,
            admitted,
            &admitted_context(&service, &core_context()).await,
            options,
        )
        .await
        .expect("the merge lands");
    assert_eq!(fences(&recorded), [chosen_at_seven()]);
}

#[tokio::test]
async fn every_commit_of_a_batch_stands_on_the_fence_of_the_batch() {
    let (service, recorded) = recording_service_counting_enqueued().await;
    let entity: Entity<_> =
        sonic_rs::from_value(&json!({"id": ENTITY_ID, "type": "Building", "category": {"type": "Property", "value": "retail"}})).expect("a batch entity");
    let admitted = admitted_batch(&service, BatchUpdate, vec![entity], &ContextSpec::core_only()).await;
    service
        .batch_update(
            SideEffectPlacement::Inline(&live_target()),
            admitted,
            OverwritePolicy::Overwrite,
            chosen_at_seven(),
        )
        .await
        .expect("the batch runs");
    let fences = fences(&recorded);
    assert!(!fences.is_empty(), "the batch committed");
    assert!(fences.iter().all(|fence| *fence == chosen_at_seven()), "{fences:?}");
}

/// A deletion stores nothing a registration could claim.
#[tokio::test]
async fn a_batch_deletion_stands_on_no_choice_of_registrations() {
    let (service, recorded) = recording_service_counting_enqueued().await;
    service
        .batch_delete(SideEffectPlacement::Inline(&live_target()), &[entity_uri()])
        .await
        .expect("the batch runs");
    let fences = fences(&recorded);
    assert!(fences.iter().all(|fence| *fence == RegistrationFence::Unfenced), "{fences:?}");
}
