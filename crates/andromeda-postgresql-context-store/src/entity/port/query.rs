use crate::entity::{page_read::ReadPage, port::classify, repo::EntityRepository};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    error::EntityError,
    port::{
        linked_target::{ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads},
        query::{EntityQueryStore, PageRead},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    page_window::PageWindow,
    projection::instance_system_times::InstanceSystemTimes,
};
use async_trait::async_trait;
use futures::{StreamExt, TryStreamExt};

#[async_trait]
impl EntityQueryStore for EntityRepository {
    async fn query_heads(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        EntityRepository::query_heads(self, target, compiled, window, count)
            .await
            .map_err(|error| classify(&error))
    }

    async fn entities_of_heads(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        heads: &[PageHead],
        instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        let entities = self
            .stream_entities_of_heads(target, compiled, heads, instance_times)
            .await
            .map_err(|error| classify(&error))?;
        Ok(entities.map_err(|error| classify(&error)).boxed())
    }

    async fn query_page(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<PageRead, EntityError> {
        let ReadPage {
            heads_read,
            total_count,
            entries,
        } = EntityRepository::query_page(self, target, compiled, window, count, instance_times)
            .await
            .map_err(|error| classify(&error))?;
        Ok(PageRead {
            heads_read,
            total_count,
            entries: entries.map_err(|error| classify(&error)).boxed(),
        })
    }

    async fn query_ids(&self, target: &ContextTarget, compiled: &CompiledEntityQuery, window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        EntityRepository::query_ids(self, target, compiled, window)
            .await
            .map_err(|error| classify(&error))
    }

    async fn linked_targets(&self, target: &ContextTarget, compiled: &CompiledEntityQuery, listing: &TargetListing<'_>) -> Result<ListedTargets, EntityError> {
        EntityRepository::linked_targets(self, target, compiled, listing)
            .await
            .map_err(|error| classify(&error))
    }
}
