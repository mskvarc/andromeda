//! Batch entity deletion (clause 5.6.10).
//!
//! Clause 5.6.10.4 runs Delete Entity (clause 5.6.6) per entity, and each is
//! read as that deletion reads it: from its outline when no subscription can
//! be owed the deletion, whole when one may be. The tombstones clause 5.6.6
//! leaves need only the outline. A notification carries the removed state and
//! its system attributes, which are unreadable once the row is gone, so a
//! watched entity is read whole, in one snapshot, before the delete. The
//! tombstones and the notification are only true of what they were read from,
//! so each delete holds only while the entity is unchanged since that read and
//! is rebuilt from a fresh one when it is not (see
//! [`crate::batch::chunk_read_modify_write`]): an instance a concurrent append
//! added is ended in the Temporal Evolution like every other.

use crate::{
    EntityService,
    batch::{
        BatchResult,
        chunk::ChunkWrite,
        chunk_read_modify_write::{ChunkRewrite, PlannedWrite},
        chunk_terms::ChunkTerms,
        deletion_read::DeletionRead,
    },
    deletion_outline::DeletionOutline,
    error::EntityError,
    notification_fanout::{ChangedEntity, MutationSnapshots},
    notification_plan::{NotificationPlan, deletion},
    side_effect::SideEffectPlacement,
    snapshot_supply::SnapshotSupply,
};
use andromeda_context_commit::{
    change_event::ChangeEvent,
    entity_mutation::EntityMutation,
    history_record::{deletion_history, deletion_tombstones},
    registration_fence::RegistrationFence,
    subscription_match::SubscriptionMatch,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_fan_out::bounded::fan_out_ordered;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::system_instant::SystemInstant};
use andromeda_ngsi_ld_model::{
    entity_change::EntityChange,
    notification::{ChangeOrigin, SysAttrsSnapshot},
};
use andromeda_telemetry::entity::{self, EntityOperation};
use chrono::Utc;
use futures::StreamExt;
use std::{collections::HashSet, sync::Arc};

/// One chunk's successfully deleted identifiers and its per-entity failures.
type DeleteChunkOutcome = (Vec<Identifier>, Vec<(Identifier, EntityError)>);

/// Deleting each entity of a chunk as an attempt read it (clause 5.6.10.4 runs
/// the behaviour of clause 5.6.6 per entity).
struct DeleteRewrite<'a> {
    /// The service whose deletion builds each write.
    service: &'a EntityService,
    /// The branch the chunk writes.
    target: &'a ContextTarget,
}

impl ChunkRewrite for DeleteRewrite<'_> {
    type Entry = Identifier;

    type Read = DeletionRead;

    fn id(entry: &Identifier) -> &Identifier {
        entry
    }

    fn build(&self, entry: Identifier, read: Option<DeletionRead>, _now: SystemInstant) -> Result<PlannedWrite<Identifier>, Box<(Identifier, EntityError)>> {
        let write = match read {
            None => {
                let error = EntityError::not_found(&entry);
                return Err(Box::new((entry, error)));
            }
            Some(DeletionRead::Outline { outline, change }) => outline_write(&entry, outline, change),
            Some(DeletionRead::Removed(snapshot)) => {
                let removed = &snapshot.state;
                let sys_attrs = &snapshot.sys_attrs;
                ChunkWrite {
                    id: entry.clone(), // clone: the entry is kept to rebuild the write if the store refuses it
                    entity: EntityMutation::Delete,
                    // Clause 5.6.6 removes current state and leaves the Temporal
                    // Evolution standing, so every instance the entity still held is
                    // recorded as ended rather than being deleted with it.
                    history: deletion_history(removed),
                    plan: NotificationPlan {
                        matches: self.service.delete_subscription_matches(self.target, &entry, removed, sys_attrs),
                        events: deletion_events(&entry, removed, sys_attrs),
                    },
                }
            }
        };
        Ok(PlannedWrite { write: Some(write), entry })
    }
}

/// The write deleting the entity `id` names, which no subscription can be
/// owed a notification for, from its outline alone: the tombstones of every
/// instance it held and of its Scope, and the change published without the
/// removed state, which no subscriber renders.
fn outline_write(id: &Identifier, outline: DeletionOutline, change: EntityChange) -> ChunkWrite {
    let DeletionOutline { types, instances, scope, .. } = outline;
    ChunkWrite {
        id: id.clone(), // clone: the entry is kept to rebuild the write if the store refuses it
        entity: EntityMutation::Delete,
        history: deletion_tombstones(instances, scope),
        plan: NotificationPlan {
            matches: Vec::new(),
            events: vec![
                ChangeEvent::builder()
                    .entity_id(id.clone()) // clone: the event owns its identifier
                    .entity_types(types)
                    .change(change)
                    .occurred_at(Utc::now())
                    .origin(ChangeOrigin::Local)
                    .build(),
            ],
        },
    }
}

impl EntityService {
    /// Delete multiple entities by ID in a single batch operation (NGSI-LD 5.6.10).
    ///
    /// The batch writes the branch `placement` names and runs its side effects
    /// where `placement` puts them. A deletion stores nothing a registration
    /// could claim, so it stands on no choice of registrations.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Persistence`] when the store could not read or
    /// commit a chunk. An identifier that names no entity, or that the batch
    /// repeats, is carried in [`BatchResult::errors`] instead, because clause
    /// 5.6.10 reports batch results per entity.
    pub async fn batch_delete(&self, placement: SideEffectPlacement<'_>, entity_ids: &[Identifier]) -> Result<BatchResult, EntityError> {
        let terms = ChunkTerms {
            placement,
            fence: RegistrationFence::Unfenced,
        };
        let timer = entity::start(EntityOperation::BatchDelete);
        let result: Result<BatchResult, EntityError> = async {
            let now = SystemInstant::new(Utc::now());
            // Clause 5.5.11.4: the first occurrence deletes, every later one is
            // answered as an entity that does not exist.
            let mut seen = HashSet::new();
            let mut unique_ids = Vec::new();
            let mut errors = Vec::new();
            for id in entity_ids {
                if seen.insert(id.as_str()) {
                    unique_ids.push(id.clone());
                } else {
                    errors.push((id.clone(), EntityError::not_found(id)));
                }
            }

            let chunk_len = self.batch_chunk_len(unique_ids.len());
            let chunk_results: Vec<Result<DeleteChunkOutcome, EntityError>> =
                fan_out_ordered(unique_ids.chunks(chunk_len), self.batch_execution.chunk_write_concurrency, |chunk| async move {
                    self.batch_delete_chunk(terms, chunk, now).await
                })
                .collect()
                .await;

            let mut success = Vec::new();
            for result in chunk_results {
                let (chunk_success, chunk_errors) = result?;
                success.extend(chunk_success);
                errors.extend(chunk_errors);
            }

            Ok(BatchResult { success, errors })
        }
        .await;
        timer.finish_result(&result);
        result
    }

    /// The durable notification records one deletion owes, mirroring the single
    /// delete (clause 5.6.6): one per subscription the deletion is owed to,
    /// carrying the removed state as its entity and previous image.
    ///
    /// The clause 4.8 system attributes travel beside the removed state,
    /// because the deleted row is gone by delivery time.
    fn delete_subscription_matches(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        removed: &Arc<EntityState>,
        sys_attrs: &SysAttrsSnapshot,
    ) -> Vec<SubscriptionMatch> {
        let deleted = ChangedEntity {
            target,
            id,
            types: removed.types().as_slice(),
        };
        let snapshots = MutationSnapshots {
            current: SnapshotSupply::Carried {
                state: removed,
                sys_attrs: Some(sys_attrs),
            },
            previous: Some(removed),
        };
        self.notifier.subscription_matches(deleted, &deletion(removed), snapshots)
    }

    /// Delete the entities `chunk` names at `now`, returning the deleted identifiers
    /// and the per-entity failures. Fails only on a store failure that concerns the whole chunk.
    async fn batch_delete_chunk(&self, terms: ChunkTerms<'_>, chunk: &[Identifier], now: SystemInstant) -> Result<DeleteChunkOutcome, EntityError> {
        let rewrite = DeleteRewrite {
            service: self,
            target: terms.target(),
        };
        let outcome = self.commit_chunk_read_modify_write(terms, &rewrite, chunk.to_vec(), now).await?;
        Ok((outcome.success, outcome.errors))
    }
}

/// The clause 5.6.10 notification one deletion raises: one change carrying
/// the Entity's deletion and every instance it took with it (clause 5.8.6).
fn deletion_events(id: &Identifier, removed: &Arc<EntityState>, sys_attrs: &SysAttrsSnapshot) -> Vec<ChangeEvent> {
    vec![
        ChangeEvent::builder()
            .entity_id(id.clone()) // clone: the event owns its identifier
            .entity_types(removed.types().as_slice().to_vec()) // clone: the event owns the names of the types it carries
            .change(deletion(removed))
            .occurred_at(Utc::now())
            .origin(ChangeOrigin::Local)
            .entity_snapshot(Some(Arc::clone(removed)))
            .previous_attributes(Some(Arc::clone(removed)))
            .sys_attrs_snapshot(Some(sys_attrs.clone())) // clone: the event owns the system times it carries
            .build(),
    ]
}
