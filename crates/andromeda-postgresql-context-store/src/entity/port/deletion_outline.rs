use crate::entity::{port::classify, repo::EntityRepository};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    deletion_outline::{DeletionOutline, DeletionWatchers},
    error::EntityError,
    port::deletion_outline::DeletionOutlineReader,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use async_trait::async_trait;
use std::collections::HashMap;

#[async_trait]
impl DeletionOutlineReader for EntityRepository {
    async fn deletion_outlines(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, DeletionOutline>, EntityError> {
        EntityRepository::deletion_outlines(self, target, ids).await.map_err(|error| classify(&error))
    }

    async fn deletion_watchers(&self, target: &ContextTarget) -> Result<DeletionWatchers, EntityError> {
        EntityRepository::deletion_watchers(self, target).await.map_err(|error| classify(&error))
    }
}
