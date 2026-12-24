//! `SourceWorklist` implementation over the claims, the owed updates and the owed
//! deletions.

use crate::{
    store_fault::persistence_error,
    subscription_forwarding::{
        repo::SubscriptionForwardingRepository,
        stored_copy::uri,
        worklist_statements::{due_deletions_statement, due_updates_statement, next_due_source_statement, stale_claims_statement},
    },
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_subscription_forwarding::{
    error::SubscriptionForwardingError,
    source_worklist::{DueWork, SourceWorklist},
};
use futures::future::BoxFuture;
use sea_query::SelectStatement;

impl SubscriptionForwardingRepository {
    /// The identifiers `named` reads.
    async fn identifiers(&self, named: &SelectStatement) -> Result<Vec<String>, SubscriptionForwardingError> {
        read_idle(self.pool(), |mut connection| async move {
            named.to_query_scalar().fetch_all(&mut *connection).await
        })
        .await
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))
    }
}

impl SourceWorklist for SubscriptionForwardingRepository {
    fn next_source<'life0, 'life1, 'async_trait>(
        &'life0 self,
        after: Option<&'life1 Identifier>,
    ) -> BoxFuture<'async_trait, Result<Option<Identifier>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let statement = &next_due_source_statement(after);
            let registration: Option<Option<String>> = read_idle(self.pool(), |mut connection| async move {
                statement.to_query_scalar().fetch_optional(&mut *connection).await
            })
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))?;
            registration.flatten().as_deref().map(uri).transpose()
        })
    }

    fn due_at<'life0, 'life1, 'async_trait>(
        &'life0 self,
        registration: &'life1 Identifier,
        limit: u32,
    ) -> BoxFuture<'async_trait, Result<Vec<DueWork>, SubscriptionForwardingError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let mut copies = self.identifiers(&stale_claims_statement(registration, limit)).await?;
            let claimed = copies.len();
            for owing in self.identifiers(&due_updates_statement(registration, limit)).await? {
                // The step a claim calls for sends what the copy is owed as well.
                if !copies[..claimed].contains(&owing) {
                    copies.push(owing);
                }
            }
            let deletions = self.identifiers(&due_deletions_statement(registration, limit)).await?;
            copies
                .iter()
                .map(|local| uri(local).map(DueWork::Copy))
                .chain(deletions.iter().map(|remote| uri(remote).map(DueWork::Deletion)))
                .collect()
        })
    }
}
