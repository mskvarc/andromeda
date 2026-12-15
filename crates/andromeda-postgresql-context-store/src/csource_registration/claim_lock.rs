//! The tenant's claim lock: how a registration write that may make a proxied
//! claim, and the local part of a distributed Entity write, begin.
//!
//! A registration write that may make a proxied claim holds the lock alone.
//! It takes it in the message that carries its `BEGIN`, as the last statement
//! there, and asks the local Entities and reads the claims of the other
//! proxied registrations only in later statements. A statement reads the
//! snapshot taken when it starts, so the statement that waits for the lock
//! never reads: it would read as things stood before it waited. The
//! transaction runs at READ COMMITTED, where each later statement takes a
//! snapshot of its own. The local part of a distributed Entity write holds the
//! lock beside other local parts, taken the same way, so a registration write
//! waits for the local parts committing before it reads the Entities, and a
//! local part begun after it waits until it ends. PostgreSQL releases the lock
//! once the commit of its holder is visible, so whichever comes next reads
//! what the one before committed. Each tenant has a database of its own, which
//! keys every advisory lock, so the lock is the tenant's alone.
//!
//! The lock is the first one either write takes, and the context source change
//! clock the last one a registration write takes, in the statement it commits
//! with. A write holding the clock never waits on the claim lock, and a local
//! part takes no clock, so the lock adds no deadlock. A write waiting on the
//! lock holds a connection, so a registration write begins through the
//! tenant's clock-writer share like every write that queues on one lock, and
//! every read it makes runs in its own transaction: a holder waiting for a
//! second connection could wait on the connections the writes queued behind it
//! hold.

use crate::csource_registration::registration_lookup::REGISTRATION_LOOKUP_PLANNING;
use andromeda_context_commit::registration_fence::ClaimOrder;
use andromeda_postgresql_seaquery::{
    advisory_lock::{LockSharing, TransactionLock},
    transaction::{Isolation, TransactionStart},
};
use andromeda_registration::store::registration_claim::RegistrationClaim;

/// The text the claim lock is keyed on, which the advisory lock functions
/// hash.
const CLAIM_LOCK_KEY: &str = "andromeda.csource_registration.claims";

/// How a registration write that may make `claim` begins.
///
/// A write that may make a proxied claim holds the claim lock alone. It reads
/// the claims of the others in its own transaction, so it begins under the
/// planning that lookup takes, and its other statements, each of which reads
/// the Entities a question names or reads or writes the rows of one
/// registration by its key, run under it too.
pub(super) fn write_start(claim: RegistrationClaim) -> TransactionStart {
    match claim {
        RegistrationClaim::Proxied => REGISTRATION_LOOKUP_PLANNING
            .transaction_at(Isolation::ReadCommitted)
            .with_lock(TransactionLock::new(CLAIM_LOCK_KEY, LockSharing::Exclusive)),
        RegistrationClaim::Additive => TransactionStart::default(),
    }
}

/// How the commit of an Entity write ordered as `order` says begins: as
/// `start` says, holding the claim lock beside the other local parts of
/// distributed writes, or without it.
#[must_use]
pub const fn local_part_start(start: TransactionStart, order: ClaimOrder) -> TransactionStart {
    match order {
        ClaimOrder::Ordered => start.with_lock(TransactionLock::new(CLAIM_LOCK_KEY, LockSharing::Shared)),
        ClaimOrder::Unordered => start,
    }
}

#[cfg(test)]
mod tests {
    use crate::csource_registration::claim_lock::{local_part_start, write_start};
    use andromeda_context_commit::registration_fence::ClaimOrder;
    use andromeda_postgresql_seaquery::{
        advisory_lock::{LockSharing, TransactionLock},
        setting::Setting,
        statement_planning::StatementPlanning,
        transaction::{Isolation, TransactionStart},
    };
    use andromeda_registration::store::registration_claim::RegistrationClaim;
    use pretty_assertions::assert_eq;

    /// The overlap lookup runs in the write, planned once per connection
    /// without its values and without parallel workers, as the forwarding
    /// lookup is, and the write holds the claim lock alone before any of it
    /// runs.
    #[test]
    fn a_write_that_may_claim_holds_the_claim_lock_alone_under_the_lookup_planning() {
        assert_eq!(
            write_start(RegistrationClaim::Proxied),
            TransactionStart::at(Isolation::ReadCommitted)
                .with_local(Setting::PlanCacheMode, "force_generic_plan")
                .with_local(Setting::MaxParallelWorkersPerGather, "0")
                .with_lock(TransactionLock::new("andromeda.csource_registration.claims", LockSharing::Exclusive))
        );
    }

    #[test]
    fn a_write_that_claims_nothing_begins_as_any_write_does() {
        assert_eq!(write_start(RegistrationClaim::Additive), TransactionStart::default());
    }

    /// The key is one text for every write of the database, and so of the
    /// tenant, and the local part of a distributed write holds the same lock
    /// beside the others, in the start its commit takes.
    #[test]
    fn the_local_part_of_a_distributed_write_holds_the_claim_lock_shared() {
        let start = StatementPlanning::GenericSerial.transaction_at(Isolation::ReadCommitted);
        assert_eq!(
            local_part_start(start.clone(), ClaimOrder::Ordered),
            start
                .clone()
                .with_lock(TransactionLock::new("andromeda.csource_registration.claims", LockSharing::Shared))
        );
        assert_eq!(local_part_start(start.clone(), ClaimOrder::Unordered), start);
    }
}
