//! What a batch deletion reads of each entity of a chunk (clause 5.6.10).
//!
//! Each entity is read as Delete Entity reads it (clause 5.6.6): its outline
//! when no subscription can be owed the deletion, its whole state when one
//! may be, which the notification renders and filters (clauses 5.8.6 and
//! 5.2.12). The outlines of the chunk and the shared store's answer whether
//! any subscription can be owed a deletion are read together, in one round
//! trip. The store answers once for the chunk and this process's subscription
//! cache for each entity. Only an entity one of them says a subscription may
//! be owed is read whole, all such entities in one more statement. A failed
//! probe reads every entity whole, so an uncertain answer costs memory, never
//! a notification.

use crate::{
    EntityService,
    batch::chunk_read_modify_write::{ChunkRead, StaleWrite},
    deletion_outline::{DeletionOutline, DeletionWatchers},
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    notification_fanout::ChangedEntity,
};
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_change::EntityChange;
use std::collections::HashMap;

/// One entity of a chunk as a batch deletion read it.
pub(super) enum DeletionRead {
    /// No subscription can be owed the deletion, so only the outline was read.
    Outline {
        /// The entity as far as its deletion reads it.
        outline: DeletionOutline,
        /// The change the deletion makes, which the watcher decision was
        /// asked about.
        change: EntityChange,
    },
    /// A subscription may be owed the deletion: the state it removes, with
    /// its system attributes.
    Removed(EntitySnapshot),
}

impl ChunkRead for DeletionRead {
    const STALE: StaleWrite = StaleWrite::Reread;

    async fn read_chunk<'a>(
        service: &'a EntityService,
        target: &'a ContextTarget,
        ids: &'a [Identifier],
    ) -> Result<HashMap<Identifier, DeletionRead>, EntityError> {
        let (outlines, stored) = futures::join!(
            service.deletion_outline.deletion_outlines(target, ids),
            service.deletion_outline.deletion_watchers(target)
        );
        let stored = DeletionWatchers::probed(stored);
        let mut reads = HashMap::with_capacity(ids.len());
        let mut watched = Vec::new();
        for (id, outline) in outlines? {
            let change = outline.change();
            let deleted = ChangedEntity {
                target,
                id: &id,
                types: &outline.types,
            };
            match service.deletion_watchers(stored, deleted, &change) {
                DeletionWatchers::None => {
                    reads.insert(id, DeletionRead::Outline { outline, change });
                }
                DeletionWatchers::Possible => watched.push(id),
            }
        }
        if !watched.is_empty() {
            let removed = service.snapshots.get_snapshot_batch(target, &watched).await?;
            reads.extend(removed.into_iter().map(|(id, snapshot)| (id, DeletionRead::Removed(snapshot))));
        }
        Ok(reads)
    }

    fn version(&self) -> EntityVersion {
        match self {
            DeletionRead::Outline { outline, .. } => outline.version,
            DeletionRead::Removed(snapshot) => snapshot.version,
        }
    }
}
