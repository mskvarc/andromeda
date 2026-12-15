//! How a registration write that may make a proxied claim begins: alone
//! among the tenant's other such writes.
//!
//! The write takes the tenant's claim lock, a transaction advisory lock, in a
//! statement of its own right after its `BEGIN`, and reads the claims of the
//! other proxied registrations only once it holds it. A statement reads the
//! snapshot taken when it starts, so the statement that waits for the lock
//! never reads the claims: it would read them as they stood before it waited.
//! The transaction runs at READ COMMITTED, where each later statement takes a
//! snapshot of its own. PostgreSQL releases the lock once the commit of its
//! holder is visible, so the next write that takes it reads the claim the
//! holder committed. Each tenant has a database of its own, which keys every
//! advisory lock, so the lock is the tenant's alone.
//!
//! The lock is the first one the write takes and the context source change
//! clock the last, in the statement the write commits with. A write holding
//! the clock never waits on the claim lock, so the two add no deadlock. A
//! write waiting on the claim lock holds a connection, so the write begins
//! through the tenant's clock-writer share like every write that queues on one
//! lock, and its overlap reads run in its own transaction: a holder waiting
//! for a second connection would wait on the connections the writes queued
//! behind it hold.

use crate::csource_registration::registration_lookup::REGISTRATION_LOOKUP_PLANNING;
use andromeda_postgresql_seaquery::{
    advisory_lock::advisory_xact_lock,
    transaction::{Isolation, TransactionStart},
};
use andromeda_registration::store::registration_claim::RegistrationClaim;
use sea_query::{Expr, Query, SelectStatement};

/// The text the claim lock is keyed on, which the advisory lock functions
/// hash.
const CLAIM_LOCK_KEY: &str = "andromeda.csource_registration.claims";

/// How a write that may make `claim` begins.
///
/// A write that may make a proxied claim reads the claims of the others in its
/// own transaction, so it begins under the planning that lookup takes, and its
/// other statements, each of which reads or writes the rows of one
/// registration by its key, run under it too.
pub(super) fn write_start(claim: RegistrationClaim) -> TransactionStart {
    match claim {
        RegistrationClaim::Proxied => REGISTRATION_LOOKUP_PLANNING.transaction_at(Isolation::ReadCommitted),
        RegistrationClaim::Additive => TransactionStart::default(),
    }
}

/// `SELECT pg_advisory_xact_lock(hashtext('andromeda.csource_registration.claims'))`:
/// wait until no other write holds the tenant's claim lock, then hold it until
/// the transaction ends.
pub(super) fn claim_lock() -> SelectStatement {
    Query::select().expr(advisory_xact_lock(Expr::val(CLAIM_LOCK_KEY))).to_owned()
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::claim_lock::{claim_lock, write_start};
    use andromeda_postgresql_seaquery::{
        setting::Setting,
        transaction::{Isolation, TransactionStart},
    };
    use andromeda_registration::store::registration_claim::RegistrationClaim;
    use pretty_assertions::assert_eq;
    use sea_query::PostgresQueryBuilder;

    /// The overlap lookup runs in the write, planned once per connection
    /// without its values and without parallel workers, as the forwarding
    /// lookup is.
    #[test]
    fn a_write_that_may_claim_begins_at_read_committed_under_the_lookup_planning() {
        assert_eq!(
            write_start(RegistrationClaim::Proxied),
            TransactionStart::at(Isolation::ReadCommitted)
                .with_local(Setting::PlanCacheMode, "force_generic_plan")
                .with_local(Setting::MaxParallelWorkersPerGather, "0")
        );
    }

    #[test]
    fn a_write_that_claims_nothing_begins_as_any_write_does() {
        assert_eq!(write_start(RegistrationClaim::Additive), TransactionStart::default());
    }

    /// The key is one text for every write of the database, and so of the
    /// tenant.
    #[test]
    fn the_claim_lock_waits_on_the_one_transaction_lock_of_the_tenant() {
        assert_eq!(
            claim_lock().to_string(PostgresQueryBuilder),
            "SELECT pg_advisory_xact_lock(hashtext('andromeda.csource_registration.claims'))"
        );
    }
}
