//! A single-entity write whose clock reads earlier than an instant the entity
//! already holds, or than a deletion that committed while it ran, lands after
//! that instant (clause 4.8: the last modification never carries an instant
//! earlier than one it replaced).

use crate::{
    admission_fixture::admitted_written,
    admitted_write::AdmittedEntity,
    compare_and_set_fixture::{
        ContendedService,
        Landed,
        Watchers,
        building_id,
        contended_service,
        from_now,
        just_after,
        landed_at,
        level_and_alarm,
        stamped_modified_at,
        stored_building,
    },
    in_memory_rows::StoredRows,
    in_memory_store::ConcurrentWriter,
    write_kind::{AppendAttributes, CreateEntity},
    write_target::WriteTarget,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::operation::selection::OverwritePolicy;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::sync::{Arc, Mutex};

/// The admitted creation of the Building `id` holding `level` and `alarm`.
async fn admitted_creation(contended: &ContendedService, id: &Identifier) -> AdmittedEntity<CreateEntity> {
    let mut payload = level_and_alarm();
    payload["id"] = json!(id.as_str());
    payload["type"] = json!("Building");
    admitted_written::<CreateEntity>(&contended.service, payload, &ContextSpec::core_only()).await
}

/// A core deletion of `a` commits after the create read its clock and
/// before the create committed: clause 5.6.1 creates `a` anew after the
/// deletion's tombstones.
#[tokio::test]
async fn a_create_of_an_identifier_deleted_after_it_read_its_clock_lands_after_the_deletion() {
    let contended = contended_service(Watchers::None).await;
    let a = building_id("a");
    contended.store.seed_at(&a, stored_building(&a, &["level"]), from_now(-60));
    let deleted: Landed = Arc::new(Mutex::new(None));
    let (recorded, retired) = (Arc::clone(&deleted), a.clone());
    contended
        .store
        .interfere(ConcurrentWriter::BeforeNextCommit(Box::new(move |rows: &mut StoredRows| {
            let at = from_now(1);
            rows.retire(&retired, at);
            *recorded.lock().expect("the instant lock is not poisoned") = Some(at);
        })));

    let admitted = admitted_creation(&contended, &a).await;
    contended
        .service
        .create(&ContextTarget::Live, &a, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the create lands");

    let deleted = landed_at(&deleted);
    let created = contended.store.modified_at(&a).expect("a is created anew");
    assert!(created > deleted, "a is created at {created}, after the deletion at {deleted}");
    assert_eq!(contended.store.submitted_for(&a).len(), 2);
}

/// Clause 5.6.1 creates an Entity anew on an identifier whose Temporal
/// Evolution stands at a later instant than the clock reads: it lands one
/// microsecond after that instant.
#[tokio::test]
async fn a_create_after_the_clock_stepped_back_lands_one_microsecond_after_the_evolution() {
    let contended = contended_service(Watchers::None).await;
    let a = building_id("a");
    let ahead = from_now(3600);
    contended.store.seed_evolution(&a, ahead);

    let admitted = admitted_creation(&contended, &a).await;
    contended
        .service
        .create(&ContextTarget::Live, &a, admitted, RegistrationFence::Unfenced)
        .await
        .expect("the create lands");

    assert_eq!(contended.store.modified_at(&a), Some(just_after(ahead)));
    let writes = contended.store.submitted_for(&a);
    assert_eq!(writes.len(), 2, "the predated create and the one after the Evolution");
    assert_eq!(stamped_modified_at(&writes[1], "level").map(SystemInstant::get), Some(just_after(ahead)));
}

/// A single read-modify-write is refused only once the clock stepped back
/// behind the entity's `modifiedAt`, and lands one microsecond after it.
#[tokio::test]
async fn an_append_after_the_clock_stepped_back_lands_one_microsecond_after_the_entity_s_instant() {
    let contended = contended_service(Watchers::None).await;
    let a = building_id("a");
    let ahead = from_now(3600);
    contended.store.seed_at(&a, stored_building(&a, &["level"]), ahead);

    let admitted = admitted_written::<AppendAttributes>(&contended.service, level_and_alarm(), &ContextSpec::core_only()).await;
    contended
        .service
        .append_attrs(
            &ContextTarget::Live,
            WriteTarget::new(&a, None),
            admitted,
            OverwritePolicy::Overwrite,
            RegistrationFence::Unfenced,
        )
        .await
        .expect("the append lands");

    assert_eq!(contended.store.modified_at(&a), Some(just_after(ahead)));
    assert_eq!(contended.store.submitted_for(&a).len(), 2);
}

/// A deletion whose clock stepped back behind the entity's `modifiedAt`
/// records its tombstones one microsecond after it.
#[tokio::test]
async fn a_delete_after_the_clock_stepped_back_records_its_deletion_one_microsecond_after_the_entity_s_instant() {
    let contended = contended_service(Watchers::None).await;
    let a = building_id("a");
    let ahead = from_now(3600);
    contended.store.seed_at(&a, stored_building(&a, &["level"]), ahead);

    contended
        .service
        .delete(&ContextTarget::Live, WriteTarget::new(&a, None))
        .await
        .expect("the deletion lands");

    assert_eq!(contended.store.evolution_at(&a), Some(just_after(ahead)));
    assert!(contended.store.stored(&a).is_none());
}
