//! Batch Entity Delete (clause 5.6.10) reads the state each entity removes
//! only when a subscription may be owed the deletion's notification, as Delete
//! Entity (clause 5.6.6) reads it.
//!
//! These tests delete the harness Building under what the shared store's
//! watcher probe answers and what this process's subscription cache holds, and
//! read off the recording committer, the state-read count and the change sink
//! whether the batch read the state, the matches it recorded (clause 5.8.6),
//! the tombstones it recorded (clauses 4.5.7 and 4.5.8) and the changes it
//! published.

use crate::{
    deletion_outline::DeletionWatchers,
    deletion_outline_fixture::ProbeAnswer,
    notification_recording_harness::{CATEGORY_IRI, CachedSubscription, ObservedService, attribute_name, live_target, probing_recording_service},
    side_effect::SideEffectPlacement,
};
use andromeda_context_commit::{atomic_write::AtomicWrite, change_event::ChangeEvent, history_record::HistoryRecord};
use andromeda_ngsi_ld_entity::reads::{attribute_change::AttributeChangeKind, removed_instance::RemovedAttributeInstance};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use pretty_assertions::assert_eq;
use std::sync::atomic::Ordering;

/// The Buildings every batch deletes.
fn buildings() -> Vec<Identifier> {
    ["urn:ngsi-ld:Building:first", "urn:ngsi-ld:Building:second"]
        .iter()
        .map(|id| id.parse().expect("a Building identifier"))
        .collect()
}

/// Delete [`buildings`] in one batch through a service whose probe answers
/// `probe` and whose cache holds `cached`.
async fn batch_deleted_through(probe: ProbeAnswer, cached: CachedSubscription) -> ObservedService {
    let observed = probing_recording_service(probe, cached).await;
    let result = observed
        .service
        .batch_delete(SideEffectPlacement::Inline(&live_target()), &buildings())
        .await
        .expect("the batch delete completes");
    assert_eq!(result.success, buildings());
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    observed
}

/// The writes the batch committed, ordered by the entity they delete.
fn committed(observed: &ObservedService) -> Vec<AtomicWrite> {
    let mut writes: Vec<AtomicWrite> = observed.recorded.lock().expect("recording mutex is not poisoned").drain(..).collect();
    writes.sort_by(|left, right| left.entity_id.as_str().cmp(right.entity_id.as_str()));
    writes
}

/// The changes the batch published, ordered by the entity they delete.
fn published(observed: &ObservedService) -> Vec<ChangeEvent> {
    let mut events: Vec<ChangeEvent> = observed.published.lock().expect("recording mutex is not poisoned").drain(..).collect();
    events.sort_by(|left, right| left.entity_id.as_str().cmp(right.entity_id.as_str()));
    events
}

/// What one record of a deletion's history ends: an instance, or the Scope
/// when `None`.
fn ended(record: &HistoryRecord) -> Option<&RemovedAttributeInstance> {
    match record {
        HistoryRecord::Tombstone(ended) => Some(ended),
        HistoryRecord::ScopeRemoval => None,
        HistoryRecord::Observations(_) | HistoryRecord::EvolutionInstances(_) | HistoryRecord::CapturedInstances(..) => {
            panic!("a deletion records only ends: {record:?}")
        }
    }
}

#[tokio::test]
async fn a_batch_deletion_no_subscription_watches_never_reads_the_removed_state() {
    let observed = batch_deleted_through(ProbeAnswer::Answers(DeletionWatchers::None), CachedSubscription::None).await;

    assert_eq!(observed.payload_reads.load(Ordering::Relaxed), 0);
    let writes = committed(&observed);
    assert_eq!(writes.len(), 2);
    for write in &writes {
        assert!(write.subscription_matches.is_empty());
        let ends: Vec<_> = write.history.iter().map(ended).collect();
        let [Some(category)] = ends.as_slice() else {
            panic!("one tombstone and no Scope removal: {ends:?}");
        };
        assert_eq!(category.key.attr, attribute_name(CATEGORY_IRI));
    }
    for event in published(&observed) {
        assert!(event.entity_snapshot.is_none() && event.previous_attributes.is_none() && event.sys_attrs_snapshot.is_none());
    }
}

#[tokio::test]
async fn a_batch_deletion_reads_the_removed_state_when_only_the_store_knows_a_watcher() {
    let observed = batch_deleted_through(ProbeAnswer::Answers(DeletionWatchers::Possible), CachedSubscription::None).await;

    assert!(observed.payload_reads.load(Ordering::Relaxed) > 0);
    // The cache of this replica holds no subscription yet, so nothing is
    // recorded here; the replica that learnt the subscription is notified
    // through the published change, which carries the removed state.
    assert!(committed(&observed).iter().all(|write| write.subscription_matches.is_empty()));
    assert!(published(&observed).iter().all(|event| event.entity_snapshot.is_some()));
}

#[tokio::test]
async fn a_batch_deletion_reads_the_removed_state_when_only_this_process_caches_a_watcher() {
    let observed = batch_deleted_through(ProbeAnswer::Answers(DeletionWatchers::None), CachedSubscription::Building).await;

    assert!(observed.payload_reads.load(Ordering::Relaxed) > 0);
    for write in committed(&observed) {
        let [matched] = write.subscription_matches.as_slice() else {
            panic!("the Building subscription is owed each deletion: {:?}", write.subscription_matches);
        };
        assert_eq!(matched.entity_id, *write.entity_id);
        let instances: Vec<_> = matched.change.instances.iter().map(|instance| (instance.kind, &instance.key.attr)).collect();
        assert_eq!(instances, vec![(AttributeChangeKind::Deleted, &attribute_name(CATEGORY_IRI))]);
        assert!(matched.entity_snapshot.is_some(), "the durable match carries the removed state");
    }
}

/// An empty cache would answer that no subscription watches, so only the
/// failed probe makes this batch read the states it removes.
#[tokio::test]
async fn a_failed_watcher_probe_reads_the_removed_states() {
    let observed = batch_deleted_through(ProbeAnswer::Fails, CachedSubscription::None).await;

    assert!(observed.payload_reads.load(Ordering::Relaxed) > 0);
    assert!(published(&observed).iter().all(|event| event.entity_snapshot.is_some()));
}

/// The one batch, deleted from the outlines and from the removed states, with
/// no subscription in this process's cache either way: the same writes hold
/// against the same versions, the same instances end, the same matches are
/// recorded and the same changes are published. Only the removed state the
/// changes carry differs, which the outline never reads.
#[tokio::test]
async fn both_batch_deletion_reads_record_and_publish_the_same() {
    let outlined = batch_deleted_through(ProbeAnswer::Answers(DeletionWatchers::None), CachedSubscription::None).await;
    let removed = batch_deleted_through(ProbeAnswer::Answers(DeletionWatchers::Possible), CachedSubscription::None).await;
    assert_eq!(outlined.payload_reads.load(Ordering::Relaxed), 0);
    assert!(removed.payload_reads.load(Ordering::Relaxed) > 0);

    let (outlined_writes, removed_writes) = (committed(&outlined), committed(&removed));
    assert_eq!(outlined_writes.len(), removed_writes.len());
    for (outlined, removed) in outlined_writes.iter().zip(&removed_writes) {
        assert_eq!(outlined.entity_id, removed.entity_id);
        assert!(outlined.entity.is_delete() && removed.entity.is_delete());
        assert_eq!(outlined.precondition, removed.precondition);
        assert_eq!(
            outlined.history.iter().map(ended).collect::<Vec<_>>(),
            removed.history.iter().map(ended).collect::<Vec<_>>()
        );
        assert_eq!(outlined.subscription_matches.len(), removed.subscription_matches.len());
    }

    let (outlined_events, removed_events) = (published(&outlined), published(&removed));
    assert_eq!(outlined_events.len(), 2);
    assert_eq!(outlined_events.len(), removed_events.len());
    for (outlined, removed) in outlined_events.iter().zip(&removed_events) {
        assert_eq!(outlined.entity_id, removed.entity_id);
        assert_eq!(outlined.entity_types, removed.entity_types);
        assert_eq!(outlined.change, removed.change);
        assert_eq!(outlined.origin, removed.origin);
    }
}
