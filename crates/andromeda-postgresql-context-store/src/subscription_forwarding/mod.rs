//! Persistence of the tenant-scoped subscription forwarding mappings, and of
//! what the companions and copies still owe.

/// When a row is due again after an attempt that did not settle it.
mod attempt_spacing;
/// The statements over the claims of copies their source has not confirmed.
mod claim_statements;
/// The link of a companion to its local subscription.
pub(crate) mod companion_link;
/// The statements over the walk that compares the companions with the
/// registrations.
pub(crate) mod comparison_statements;
/// `CompanionComparison` implementation.
pub mod comparison_store;
/// The statements that name every copy a source may hold, or forget copies.
pub(crate) mod copy_identifiers;
/// The updates and deletions a change of a subscription or a registration owes,
/// written in the transaction of the change.
pub(crate) mod owed_changes;
/// The statements over the companions and copies owed an update.
pub(crate) mod redirect_statements;
/// `RedirectLedger` implementation.
pub mod redirect_store;
/// The repository struct.
pub mod repo;
/// The statements over the copies recorded at the context sources.
pub(crate) mod statements;
/// `SubscriptionForwardingStore` implementation.
pub mod store;
/// Reading what the tables hold of a copy.
mod stored_copy;
/// The statements that owe the adopted terms to what was placed before them.
mod terms_backlog_statements;
/// The statements over the settings the companions and copies are placed under.
pub(crate) mod terms_statements;
/// The statements over the copies owed their deletion.
pub(crate) mod withdrawal_statements;
/// `WithdrawalLedger` implementation.
pub mod withdrawal_store;
/// The statements that find what is due at the sources.
mod worklist_statements;
/// `SourceWorklist` implementation.
pub mod worklist_store;

#[cfg(test)]
mod tests {
    use crate::store_fault::persistence_error;
    use andromeda_subscription_forwarding::error::SubscriptionForwardingError;

    #[test]
    fn a_pool_timeout_becomes_store_saturated() {
        assert!(matches!(
            persistence_error::<SubscriptionForwardingError>(sqlx::Error::PoolTimedOut),
            SubscriptionForwardingError::StoreSaturated
        ));
        assert!(matches!(
            persistence_error::<SubscriptionForwardingError>(sqlx::Error::RowNotFound),
            SubscriptionForwardingError::Persistence { .. }
        ));
    }
}
