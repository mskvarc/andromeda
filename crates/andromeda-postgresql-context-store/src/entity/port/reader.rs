use crate::entity::{port::classify, repo::EntityRepository};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    entity_snapshot::EntitySnapshot,
    error::EntityError,
    port::{
        entity_snapshot_reader::EntitySnapshotReader,
        entity_state_reader::EntityStateReader,
        entity_system_times_reader::EntitySystemTimesReader,
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
    },
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_ngsi_ld_query::projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes};
use andromeda_postgresql_pool::pool_share::PoolLane;
use async_trait::async_trait;
use std::{collections::HashMap, sync::Arc};

/// The state a merge starts from is the write's, and is read on the whole
/// pool.
#[async_trait]
impl EntityStateReader for EntityRepository {
    async fn get(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<Arc<EntityState>>, EntityError> {
        EntityRepository::get(self, target, id)
            .await
            .map(|state| state.map(Arc::new))
            .map_err(|error| classify(&error))
    }
}

/// The snapshots a mutation starts from are the write's, and are read on the
/// whole pool.
#[async_trait]
impl EntitySnapshotReader for EntityRepository {
    async fn get_snapshot(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<EntitySnapshot>, EntityError> {
        EntityRepository::get_snapshot(self, target, id).await.map_err(|error| classify(&error))
    }

    async fn get_snapshot_batch(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, EntitySnapshot>, EntityError> {
        EntityRepository::get_snapshot_batch(self, target, ids).await.map_err(|error| classify(&error))
    }
}

/// A retrieval and the Entities a query page reads by identifier are read
/// requests, and run on the read share.
#[async_trait]
impl RetrievedEntityReader for EntityRepository {
    async fn get_batch(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        EntityRepository::get_batch(self, PoolLane::Reads, target, ids)
            .await
            .map_err(|error| classify(&error))
    }

    async fn get_with_sys_attrs(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        returned: &ReturnedAttributes<'_>,
        instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        EntityRepository::get_with_sys_attrs(self, PoolLane::Reads, target, id, returned, instance_times)
            .await
            .map_err(|error| classify(&error))
    }
}

#[async_trait]
impl EntitySystemTimesReader for EntityRepository {
    async fn get_sys_attrs_batch(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, SysAttrsSnapshot>, EntityError> {
        EntityRepository::get_sys_attrs_batch(self, target, ids).await.map_err(|error| classify(&error))
    }
}
