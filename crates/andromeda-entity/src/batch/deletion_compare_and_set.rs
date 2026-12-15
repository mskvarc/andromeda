//! Batch Entity Delete (clause 5.6.10) holds against the version it read, on
//! both of the reads it makes.
//!
//! Clause 5.6.10.4 runs Delete Entity (clause 5.6.6) per entity, which ends
//! every instance the entity held when it was deleted. These tests add an
//! instance to a stored Building between the batch's read and its commit, as
//! another broker replica would, and prove the deletion is read again and ends
//! the added instance too, whether it read only the outline or the removed
//! state.

use crate::{
    compare_and_set_fixture::{Watchers, adds_attribute, building_id, contended_service, held_version, stored_building, term, tombstoned_terms},
    side_effect::SideEffectPlacement,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::reads::attribute_change::AttributeChangeKind;
use pretty_assertions::assert_eq;
use std::{
    slice::from_ref,
    sync::{Arc, Mutex},
};

/// The terms `expected` names, as the fixture lists them.
fn terms(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|name| (*name).to_owned()).collect()
}

/// With no subscription to notify, neither attempt reads more than the
/// outline, and the one that landed ends the instance added after the first.
#[tokio::test]
async fn a_batch_delete_from_the_outline_superseded_by_another_writer_ends_the_instance_it_added() {
    let contended = contended_service(Watchers::None).await;
    let id = building_id("a");
    contended.store.seed(&id, stored_building(&id, &["seed"]));
    let (_, read_version) = contended.store.stored(&id).expect("the Building is stored");
    let concurrent = Arc::new(Mutex::new(None));
    contended.store.interfere(adds_attribute(&id, "other", &concurrent));

    let result = contended
        .service
        .batch_delete(SideEffectPlacement::Inline(&ContextTarget::Live), from_ref(&id))
        .await
        .expect("the batch completes");

    assert_eq!(result.success, vec![id.clone()]);
    let writes = contended.store.submitted_for(&id);
    assert_eq!(writes.len(), 2, "the superseded attempt and the one that landed");
    assert_eq!(held_version(&writes[0]), read_version);
    assert_eq!(Some(held_version(&writes[1])), *concurrent.lock().expect("the version lock is not poisoned"));
    assert_eq!(tombstoned_terms(&writes[0]), terms(&["seed"]));
    assert_eq!(tombstoned_terms(&writes[1]), terms(&["other", "seed"]));
    assert_eq!(contended.store.payload_reads(), 0, "the outline path never decodes the state");
    assert!(contended.store.stored(&id).is_none());
}

/// With a Building subscription to notify, the batch reads the removed state;
/// the match and the tombstones of the attempt that landed are both computed
/// from the state that included the added instance.
#[tokio::test]
async fn a_batch_delete_from_the_removed_state_superseded_by_another_writer_notifies_the_instance_it_added() {
    let contended = contended_service(Watchers::Building).await;
    let id = building_id("a");
    contended.store.seed(&id, stored_building(&id, &["seed"]));
    let concurrent = Arc::new(Mutex::new(None));
    contended.store.interfere(adds_attribute(&id, "other", &concurrent));

    let result = contended
        .service
        .batch_delete(SideEffectPlacement::Inline(&ContextTarget::Live), from_ref(&id))
        .await
        .expect("the batch completes");

    assert_eq!(result.success, vec![id.clone()]);
    let writes = contended.store.submitted_for(&id);
    assert_eq!(writes.len(), 2, "the superseded attempt and the one that landed");
    assert_eq!(Some(held_version(&writes[1])), *concurrent.lock().expect("the version lock is not poisoned"));
    assert_eq!(tombstoned_terms(&writes[1]), terms(&["other", "seed"]));
    let [matched] = writes[1].subscription_matches.as_slice() else {
        panic!("the Building subscription is owed the deletion: {:?}", writes[1].subscription_matches);
    };
    let mut deleted: Vec<&str> = matched
        .change
        .instances
        .iter()
        .filter(|instance| instance.kind == AttributeChangeKind::Deleted)
        .map(|instance| instance.key.attr.as_str())
        .collect();
    deleted.sort_unstable();
    assert_eq!(deleted, vec![term("other"), term("seed")]);
    assert!(contended.store.payload_reads() > 0);
    assert!(contended.store.stored(&id).is_none());
}
