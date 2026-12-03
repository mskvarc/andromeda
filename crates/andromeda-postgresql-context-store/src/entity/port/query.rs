use crate::entity::{port::classify, repo::EntityRepository};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{error::EntityError, port::query::EntityQueryStore, query_outcome::QueryOutcome};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    page_window::PageWindow,
    projection::instance_system_times::InstanceSystemTimes,
};
use async_trait::async_trait;

#[async_trait]
impl EntityQueryStore for EntityRepository {
    async fn query_compiled(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<QueryOutcome, EntityError> {
        EntityRepository::query_compiled(self, target, compiled, window, count, instance_times)
            .await
            .map_err(|error| classify(&error))
    }

    async fn query_ids(&self, target: &ContextTarget, compiled: &CompiledEntityQuery, window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        EntityRepository::query_ids(self, target, compiled, window)
            .await
            .map_err(|error| classify(&error))
    }
}
