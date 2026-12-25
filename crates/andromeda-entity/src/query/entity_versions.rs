//! The entities a read holds itself as versions to merge with what context
//! sources answered, and the merged versions compacted for the response
//! (clauses 4.5.5, 5.7.1.4, 5.7.2.4).
//!
//! A version is an entity in the model beside its entity-level clause 4.8
//! system times. The local store's and every source's versions of one entity
//! merge on the model, by expanded name, and the result is compacted once
//! under the request context: what the response writes is decided after the
//! merge, the same way for every holder.

use crate::{
    error::EntityError,
    port::retrieved_entity::RetrievedEntity,
    query::{EntityQueryService, dataset_filter::filter_entity_by_dataset_id},
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::context_compactor::ContextCompactor};
use andromeda_ngsi_ld_compaction::entity_compactor::{EntityCompactor, EntityRead};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{entity::Entity, entity_system_times::EntitySystemTimes, notification::SysAttrsSnapshot};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::Utc;
use std::sync::Arc;

/// How merged versions are written for a response.
#[derive(Clone, Copy, Debug)]
pub struct VersionRead<'r> {
    /// The identifier each version is named by, when the read was keyed by
    /// one (a retrieval).
    pub id_override: Option<&'r Identifier>,
    /// Whether the clause 4.8 system times are written.
    pub sys_attrs: SysAttrsInclusion,
    /// The attribute instances the response is narrowed to; empty selects all
    /// (clause 4.5.5).
    pub dataset_ids: &'r [DatasetSelector],
}

/// A locally held entity as the version the merge builds on.
#[must_use]
pub fn held_version(retrieved: RetrievedEntity) -> ReceivedState {
    let RetrievedEntity { state, sys_attrs } = retrieved;
    ReceivedState {
        // clone: the store shares a decoded state with its cache, the merge
        // folds other versions into its own copy
        state: Arc::unwrap_or_clone(state),
        system_times: stored_system_times(&sys_attrs),
        linked: Vec::new(),
    }
}

/// The entity-level system times the store holds of an entity, as those of a version.
pub(crate) const fn stored_system_times(sys_attrs: &SysAttrsSnapshot) -> EntitySystemTimes {
    EntitySystemTimes {
        created_at: Some(sys_attrs.created_at),
        modified_at: Some(sys_attrs.modified_at),
        deleted_at: None,
    }
}

impl EntityQueryService {
    /// The compact entities `versions` are under `context`, each written as
    /// `read` asks.
    ///
    /// # Errors
    ///
    /// Returns the failure compaction reports for a version that does not
    /// compact under `context`.
    pub async fn compact_versions(&self, versions: &[ReceivedState], read: &VersionRead<'_>, context: &ContextSpec) -> Result<Vec<Entity>, EntityError> {
        let compactor = self.engine().compactor(context);
        let compaction = VersionCompaction::new(&compactor, read);
        let mut entities = Vec::with_capacity(versions.len());
        for version in versions {
            entities.push(compaction.compact(version).await?);
        }
        Ok(entities)
    }
}

/// The versions of one read compacted one at a time under one request
/// context, which is processed once for all of them.
#[derive(Debug)]
pub struct VersionCompaction<'c> {
    /// The entity walk over the request context.
    entity_compactor: EntityCompactor<'c>,
    /// How each entity is written.
    entity_read: EntityRead<'c>,
    /// The clause 4.5.5 `datasetId` instances each entity keeps.
    dataset_ids: &'c [DatasetSelector],
}

impl<'c> VersionCompaction<'c> {
    /// The compaction of versions under `compactor`, the request context, each
    /// written as `read` asks.
    #[must_use]
    pub fn new(compactor: &'c ContextCompactor<'c>, read: &VersionRead<'c>) -> VersionCompaction<'c> {
        VersionCompaction {
            entity_compactor: EntityCompactor::new(compactor),
            entity_read: EntityRead {
                id_override: read.id_override,
                sys_attrs: read.sys_attrs,
                now: Utc::now(),
            },
            dataset_ids: read.dataset_ids,
        }
    }

    /// The compact entity `version` is.
    ///
    /// # Errors
    ///
    /// Returns the failure compaction reports for a version that does not
    /// compact under the request context.
    pub async fn compact(&self, version: &ReceivedState) -> Result<Entity, EntityError> {
        self.compact_state(&version.state, version.system_times).await
    }

    /// The compact entity `state` is, whose entity-level system times are
    /// `system_times`.
    ///
    /// # Errors
    ///
    /// As [`VersionCompaction::compact`].
    pub(crate) async fn compact_state(&self, state: &EntityState, system_times: EntitySystemTimes) -> Result<Entity, EntityError> {
        let mut entity = self.entity_compactor.entity(state, &self.entity_read).await?;
        // Clause 4.8: the entity-level system times are the version's own,
        // read beside the state rather than held in it.
        if self.entity_read.sys_attrs == SysAttrsInclusion::Include {
            system_times.restore(&mut entity);
        }
        if !self.dataset_ids.is_empty() {
            filter_entity_by_dataset_id(&mut entity, self.dataset_ids);
        }
        Ok(entity)
    }
}
