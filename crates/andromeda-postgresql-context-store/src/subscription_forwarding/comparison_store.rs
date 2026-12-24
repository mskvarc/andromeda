//! `CompanionComparison` implementation over the one row of
//! `registration_comparison`.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        comparison_statements::{WalkRow, begin_walk_statement, compared_statement, next_companions_statement, walk_statement},
        repo::SubscriptionForwardingRepository,
        stored_copy::uri,
    },
};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription_forwarding::{
    companion_comparison::{CompanionComparison, ComparisonPage, ComparisonStart},
    error::SubscriptionForwardingError,
};
use futures::future::BoxFuture;

impl CompanionComparison for SubscriptionForwardingRepository {
    fn next_page<'life0, 'async_trait>(&'life0 self, limit: u32) -> BoxFuture<'async_trait, Result<Option<ComparisonPage>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.run(&begin_walk_statement()).await?;
            let walk: Option<WalkRow> = walk_statement()
                .to_query_as()
                .fetch_optional(self.pool())
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            let Some((since, after, last)) = walk else {
                return Ok(None);
            };
            let rows: Vec<(i64, String)> = next_companions_statement(after, last, limit)
                .to_query_as()
                .fetch_all(self.pool())
                .await
                .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            Ok(Some(ComparisonPage {
                start: ComparisonStart { since, after },
                end: rows.last().map(|(key, _)| *key),
                companions: rows.iter().map(|(_, local)| uri(local)).collect::<Result<_, _>>()?,
            }))
        })
    }

    fn compared<'life0, 'life1, 'async_trait>(&'life0 self, page: &'life1 ComparisonPage) -> BoxFuture<'async_trait, Result<(), SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.run(&compared_statement(page)).await.map(drop) })
    }
}
