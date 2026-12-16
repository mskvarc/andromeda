//! Keeping the entity spatial index in step with every live commit.
//!
//! Under `commit-synchronous` consistency the index is updated on the commit
//! path, before the write that changed an entity's location returns. The
//! update is made here, around the commit port every current-state write goes
//! through, entity, batch, purge and expiry writes as much as the placeholder
//! a temporal write creates, rather than at each of their call sites, so no
//! write path can be left out.
//!
//! Three properties keep the index from ever missing an entity the store holds:
//!
//! - Before the commit, the entity's new geometry is *added* to the index
//!   beside its current one. The index therefore holds the entity wherever the
//!   commit may leave it, including when the commit future is dropped after the
//!   store committed but before the outcome was read.
//! - After the commit, a landed write *replaces* the entity's entries with its
//!   new state, and a landed deletion removes them. A write that did not land
//!   leaves the added geometry behind, which can only widen a candidate set:
//!   the store re-verifies every candidate the index hands it.
//! - The commit and its index update run under a per-entity lock, so two
//!   writes of one entity are applied to the index in the order the store
//!   committed them.

use crate::{id_lock::IdLocks, spatial_placement::LocationPlacement};
use andromeda_context_commit::{
    atomic_write::AtomicWrite,
    commit_preparation::{PreparationFuture, PreparedCommit},
    commit_replay::CommitReplay,
    committer::{CommitFuture, ContextCommitter},
    entity_mutation::EntityMutation,
    error::CommitError,
    registration_fence::RegistrationFence,
    write_outcome::WriteOutcome,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_spelling::IdentifierSpelling, time::system_instant::SystemInstant};
use andromeda_spatial_index::entity::index::SpatialEntityIndex;
use std::sync::Arc;

/// A commit port that updates the live branch's spatial index around every
/// commit it forwards.
pub struct SpatialIndexingCommitter {
    /// The commit port every write is forwarded to.
    inner: Arc<dyn ContextCommitter>,
    /// The live branch's spatial index.
    index: Arc<SpatialEntityIndex>,
    /// Which partitions an entity's location occupies.
    placement: LocationPlacement,
    /// Per-entity locks ordering one entity's commits and index updates.
    locks: IdLocks,
}

impl SpatialIndexingCommitter {
    /// Keep `index` in step with every live commit forwarded to `inner`.
    #[must_use]
    pub fn new(inner: Arc<dyn ContextCommitter>, index: Arc<SpatialEntityIndex>, placement: LocationPlacement) -> SpatialIndexingCommitter {
        SpatialIndexingCommitter {
            inner,
            index,
            placement,
            locks: IdLocks::default(),
        }
    }

    /// Forward one commit, updating the index around it when it targets the
    /// live branch.
    async fn forward(&self, target: &ContextTarget, writes: Vec<AtomicWrite>, kind: CommitKind<'_>) -> Result<Vec<WriteOutcome>, CommitError> {
        // A Snapshot branch is never indexed: its queries always go to the store.
        if target.snapshot().is_some() {
            return self.commit_inner(target, writes, kind).await;
        }
        let changes: Vec<IndexChange> = writes.iter().map(IndexChange::of).collect();
        let _guards = self.locks.lock_all(target, changes.iter().filter_map(IndexChange::entity).collect()).await;
        for change in &changes {
            change.anticipate(&self.index, &self.placement);
        }
        let outcomes = self.commit_inner(target, writes, kind).await?;
        for (change, outcome) in changes.into_iter().zip(&outcomes) {
            change.settle(&self.index, &self.placement, outcome);
        }
        Ok(outcomes)
    }

    /// Forward one commit to the wrapped port.
    async fn commit_inner(&self, target: &ContextTarget, writes: Vec<AtomicWrite>, kind: CommitKind<'_>) -> Result<Vec<WriteOutcome>, CommitError> {
        match kind {
            CommitKind::Fresh(accepted_at, fence) => self.inner.commit(target, accepted_at, writes, fence).await,
            CommitKind::Prepared(accepted_at, prepared) => prepared.commit(accepted_at, writes).await,
            CommitKind::Enqueued(accepted_at, fence) => self.inner.commit_enqueued(accepted_at, writes, fence).await,
            CommitKind::Replayed(replay) => self.inner.commit_replayed(target, replay, writes).await,
        }
    }
}

/// Which commit of the wrapped port one forwarded commit is.
enum CommitKind<'a> {
    /// [`ContextCommitter::commit`] of writes accepted at this instant, under
    /// this fence.
    Fresh(SystemInstant, RegistrationFence),
    /// The commit the wrapped port prepared, of writes accepted at this
    /// instant.
    Prepared(SystemInstant, Box<dyn PreparedCommit<'a> + 'a>),
    /// [`ContextCommitter::commit_enqueued`] of writes accepted at this
    /// instant, on the live branch, under this fence.
    Enqueued(SystemInstant, RegistrationFence),
    /// [`ContextCommitter::commit_replayed`] of this replay.
    Replayed(CommitReplay),
}

impl ContextCommitter for SpatialIndexingCommitter {
    fn commit(&self, target: &ContextTarget, accepted_at: SystemInstant, writes: Vec<AtomicWrite>, fence: RegistrationFence) -> CommitFuture<'_> {
        let target = target.clone(); // clone: the owned future outlives the borrowed target
        Box::pin(async move { self.forward(&target, writes, CommitKind::Fresh(accepted_at, fence)).await })
    }

    fn prepare(&self, target: &ContextTarget, fence: RegistrationFence) -> PreparationFuture<'_> {
        let target = target.clone(); // clone: the preparation outlives the borrowed target
        Box::pin(async move {
            let inner = self.inner.prepare(&target, fence).await;
            let prepared: Box<dyn PreparedCommit<'_> + '_> = Box::new(IndexedPreparation {
                committer: self,
                target,
                inner,
            });
            prepared
        })
    }

    fn commit_enqueued(&self, accepted_at: SystemInstant, writes: Vec<AtomicWrite>, fence: RegistrationFence) -> CommitFuture<'_> {
        Box::pin(async move { self.forward(&ContextTarget::Live, writes, CommitKind::Enqueued(accepted_at, fence)).await })
    }

    fn commit_replayed(&self, target: &ContextTarget, replay: CommitReplay, writes: Vec<AtomicWrite>) -> CommitFuture<'_> {
        let target = target.clone(); // clone: the owned future outlives the borrowed target
        Box::pin(async move { self.forward(&target, writes, CommitKind::Replayed(replay)).await })
    }
}

/// A commit the wrapped port prepared, its index updated around it as every
/// forwarded commit's is.
struct IndexedPreparation<'a> {
    /// The committer whose index the commit updates.
    committer: &'a SpatialIndexingCommitter,
    /// The branch the writes target.
    target: ContextTarget,
    /// The wrapped port's preparation.
    inner: Box<dyn PreparedCommit<'a> + 'a>,
}

impl<'a> PreparedCommit<'a> for IndexedPreparation<'a> {
    fn commit(self: Box<Self>, accepted_at: SystemInstant, writes: Vec<AtomicWrite>) -> CommitFuture<'a> {
        let IndexedPreparation { committer, target, inner } = *self;
        Box::pin(async move { committer.forward(&target, writes, CommitKind::Prepared(accepted_at, inner)).await })
    }
}

/// What one write does to the index once its outcome is known.
enum IndexChange {
    /// The write states the entity's whole current state.
    Restate {
        /// The entity written, sharing the write's identifier.
        entity_id: Arc<Identifier>,
        /// The entity's identifier as the index holds it, spelled once for both
        /// the entries anticipated and the entries settled.
        spelling: IdentifierSpelling,
        /// The state the write commits, shared with it: the partitions its
        /// location occupies are read off it, borrowing its geometry.
        state: Arc<EntityState>,
    },
    /// The write deletes the entity.
    Remove {
        /// The entity deleted, sharing the write's identifier.
        entity_id: Arc<Identifier>,
    },
    /// The write leaves the entity's current state alone.
    Unchanged,
}

impl IndexChange {
    /// The index change one write makes if it lands.
    fn of(write: &AtomicWrite) -> IndexChange {
        let entity_id = || Arc::clone(&write.entity_id);
        match &write.entity {
            EntityMutation::Insert(record) | EntityMutation::Update(record) => IndexChange::Restate {
                entity_id: entity_id(),
                spelling: IdentifierSpelling::from(&*write.entity_id),
                state: Arc::clone(&record.state),
            },
            EntityMutation::Delete => IndexChange::Remove { entity_id: entity_id() },
            EntityMutation::None => IndexChange::Unchanged,
        }
    }

    /// The entity this change concerns, if it concerns one.
    fn entity(&self) -> Option<&Identifier> {
        match self {
            IndexChange::Restate { entity_id, .. } | IndexChange::Remove { entity_id } => Some(&**entity_id),
            IndexChange::Unchanged => None,
        }
    }

    /// Make the entity reachable wherever the write may leave it, before the
    /// write commits.
    fn anticipate(&self, index: &SpatialEntityIndex, placement: &LocationPlacement) {
        match self {
            IndexChange::Restate { spelling, state, .. } => {
                index.anticipate_entity(spelling.clone(), placement.of(state.types().as_slice(), state.location_geometry()));
            }
            // Keeping the entity's current entries until the deletion lands is
            // what keeps it reachable if the deletion does not.
            IndexChange::Remove { .. } | IndexChange::Unchanged => {}
        }
    }

    /// Settle the index to what the write actually did.
    fn settle(self, index: &SpatialEntityIndex, placement: &LocationPlacement, outcome: &WriteOutcome) {
        match (self, outcome) {
            (IndexChange::Restate { spelling, state, .. }, WriteOutcome::Created(_) | WriteOutcome::Updated(_)) => {
                index.replace_entity(spelling, placement.of(state.types().as_slice(), state.location_geometry()));
            }
            (IndexChange::Remove { entity_id }, WriteOutcome::Deleted(..)) => index.remove(&entity_id),
            // A write that did not land leaves the store as it was; whatever it
            // anticipated only widens a candidate set until the entity's next
            // write or the next rebuild.
            (
                IndexChange::Restate { .. } | IndexChange::Remove { .. } | IndexChange::Unchanged,
                WriteOutcome::Created(_)
                | WriteOutcome::Updated(_)
                | WriteOutcome::Deleted(..)
                | WriteOutcome::AlreadyExists
                | WriteOutcome::NotFound
                | WriteOutcome::Superseded
                | WriteOutcome::Skipped
                | WriteOutcome::NoEntityChange
                | WriteOutcome::Predated(_)
                | WriteOutcome::Refused(_),
            ) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        recording_ports::{Script, ScriptedCommitter},
        spatial_indexing_committer::SpatialIndexingCommitter,
        spatial_placement::LocationPlacement,
    };
    use andromeda_context_commit::{
        atomic_write::AtomicWrite,
        committer::ContextCommitter,
        deleted_entity::DeletedEntity,
        entity_mutation::EntityMutation,
        entity_record::{EntityRecord, SearchProjection},
        registration_fence::RegistrationFence,
        store_instant::StoreInstant,
        write_outcome::WriteOutcome,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        linear_ring::LinearRing,
        position::Position,
    };
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_spelling::IdentifierSpelling, time::system_instant::SystemInstant};
    use andromeda_spatial_index::{
        entity::{
            index::{Admitted, SpatialEntityIndex},
            ordered_read::{CandidateChunk, OrderedFrom},
        },
        key::SpatialKey,
    };
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::Utc;
    use futures::FutureExt;
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };

    /// The instant a test commit is accepted at.
    fn accepted() -> SystemInstant {
        SystemInstant::new(Utc::now())
    }

    fn vehicle() -> Identifier {
        "urn:ngsi-ld:Vehicle:A".parse().expect("a well-formed URI")
    }

    /// The vehicle as the index names it.
    fn indexed_vehicle() -> IdentifierSpelling {
        IdentifierSpelling::from(&vehicle())
    }

    /// A vehicle whose default `location` is the Point `(x, 0)`.
    fn located_at(x: f64) -> EntityMutation {
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:A",
            "@type": ["https://example.org/Vehicle"],
            "https://uri.etsi.org/ngsi-ld/location": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{
                    "@type": ["https://purl.org/geojson/vocab#Point"],
                    "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": x}, {"@value": 0.0}]}]
                }]
            }]
        }]);
        let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes");
        let projection = SearchProjection {
            types: vec!["https://example.org/Vehicle".parse().expect("a well-formed type")],
            ..SearchProjection::default()
        };
        EntityMutation::Update(EntityRecord::from_parts(Arc::new(state), projection, None, None))
    }

    fn write(entity: EntityMutation) -> AtomicWrite {
        AtomicWrite::builder().entity_id(Arc::new(vehicle())).entity(entity).build()
    }

    fn seeded_index() -> Arc<SpatialEntityIndex> {
        let index = Arc::new(SpatialEntityIndex::new());
        let placement = LocationPlacement::new(TenantRef::UnnamedDefault).expect("the core location term is an attribute name");
        index.rebuild(placement.tenant(), placement.geoproperty(), HashMap::new(), index.current_generation());
        index
    }

    fn committer(index: &Arc<SpatialEntityIndex>, script: Script) -> SpatialIndexingCommitter {
        SpatialIndexingCommitter::new(
            Arc::new(ScriptedCommitter(script)),
            Arc::clone(index),
            LocationPlacement::new(TenantRef::UnnamedDefault).expect("the core location term is an attribute name"),
        )
    }

    /// The vehicles the index holds within one degree of `(x, 0)`.
    fn around(index: &SpatialEntityIndex, x: f64) -> Option<HashSet<IdentifierSpelling>> {
        let key = SpatialKey::new(
            TenantRef::UnnamedDefault,
            IriBuf::new("https://example.org/Vehicle".to_owned()).expect("a well-formed IRI"),
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
        );
        let square = GeometryForm::Polygon(PolygonRings::new(vec![
            LinearRing::try_new(vec![
                Position::try_new(x - 1.0, -1.0, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(x + 1.0, -1.0, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(x + 1.0, 1.0, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(x - 1.0, 1.0, None).expect("a test position lies on the CRS84 axes"),
                Position::try_new(x - 1.0, -1.0, None).expect("a test position lies on the CRS84 axes"),
            ])
            .expect("a test square is a closed ring"),
        ]));
        let every = CandidateChunk {
            admitted: Admitted::Every,
            from: OrderedFrom::First,
            size: usize::MAX,
        };
        index
            .ordered(&key, &GeoRel::Within, &square, every)
            .map(|answer| answer.ids.into_iter().collect())
    }

    fn deleted() -> WriteOutcome {
        WriteOutcome::Deleted(
            DeletedEntity {
                id: vehicle(),
                created_at: Utc::now(),
                modified_at: Utc::now(),
                expires_at: None,
            },
            StoreInstant::new(Utc::now()),
        )
    }

    #[tokio::test]
    async fn a_landed_write_is_in_the_index_before_the_commit_returns() {
        let index = seeded_index();
        let committer = committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))));
        committer
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        assert_eq!(around(&index, 0.0), Some(HashSet::from([indexed_vehicle()])));
    }

    #[tokio::test]
    async fn a_landed_move_leaves_the_old_location() {
        let index = seeded_index();
        let committer = committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))));
        committer
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        committer
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(20.0))], RegistrationFence::Unfenced)
            .await
            .expect("the move lands");
        assert_eq!(around(&index, 0.0), Some(HashSet::new()));
        assert_eq!(around(&index, 20.0), Some(HashSet::from([indexed_vehicle()])));
    }

    #[tokio::test]
    async fn a_superseded_write_keeps_the_entity_where_the_store_still_has_it() {
        let index = seeded_index();
        committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))))
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        committer(&index, Script::Answer(|| WriteOutcome::Superseded))
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(20.0))], RegistrationFence::Unfenced)
            .await
            .expect("the commit answers");
        assert_eq!(around(&index, 0.0), Some(HashSet::from([indexed_vehicle()])));
    }

    #[tokio::test]
    async fn a_commit_dropped_before_its_outcome_leaves_the_entity_reachable_at_its_new_location() {
        let index = seeded_index();
        committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))))
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        let hanging = committer(&index, Script::Hang);
        assert!(
            hanging
                .commit(&ContextTarget::Live, accepted(), vec![write(located_at(20.0))], RegistrationFence::Unfenced)
                .now_or_never()
                .is_none()
        );
        assert_eq!(around(&index, 0.0), Some(HashSet::from([indexed_vehicle()])));
        assert_eq!(around(&index, 20.0), Some(HashSet::from([indexed_vehicle()])));
    }

    #[tokio::test]
    async fn a_landed_deletion_removes_the_entity_and_a_refused_one_keeps_it() {
        let index = seeded_index();
        committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))))
            .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        committer(&index, Script::Answer(|| WriteOutcome::NotFound))
            .commit(
                &ContextTarget::Live,
                accepted(),
                vec![write(EntityMutation::Delete)],
                RegistrationFence::Unfenced,
            )
            .await
            .expect("the commit answers");
        assert_eq!(around(&index, 0.0), Some(HashSet::from([indexed_vehicle()])));
        committer(&index, Script::Answer(deleted))
            .commit(
                &ContextTarget::Live,
                accepted(),
                vec![write(EntityMutation::Delete)],
                RegistrationFence::Unfenced,
            )
            .await
            .expect("the deletion lands");
        assert_eq!(around(&index, 0.0), Some(HashSet::new()));
    }

    #[tokio::test]
    async fn a_snapshot_branch_write_never_reaches_the_live_index() {
        let index = seeded_index();
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(
            SnapshotKey::try_from(3).expect("positive key"),
            "urn:ngsi-ld:Snapshot:a".parse().expect("a well-formed URI"),
        ));
        committer(&index, Script::Answer(|| WriteOutcome::Updated(StoreInstant::new(Utc::now()))))
            .commit(&snapshot, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
            .await
            .expect("the write lands");
        assert_eq!(around(&index, 0.0), Some(HashSet::new()));
    }

    #[tokio::test]
    async fn a_failed_commit_reports_its_error() {
        let index = seeded_index();
        assert!(
            committer(&index, Script::Fail)
                .commit(&ContextTarget::Live, accepted(), vec![write(located_at(0.0))], RegistrationFence::Unfenced)
                .await
                .is_err()
        );
    }
}
