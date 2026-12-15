//! The tenant's claim lock: how a registration write that may make a proxied
//! claim, and the local part of a distributed Entity write, begin.
//!
//! A registration write that may make a proxied claim holds the lock alone. A
//! creation takes it in the message that carries its `BEGIN`, as the last
//! statement there. An update learns whether it claims only once it has read
//! the registration it holds, so it takes the lock then, in a statement of its
//! own. Either asks the local Entities and reads the claims of the other
//! proxied registrations only in later statements. A statement reads the
//! snapshot taken when it starts, so the statement that waits for the lock
//! never reads: it would read as things stood before it waited. The
//! transaction runs at READ COMMITTED, where each later statement takes a
//! snapshot of its own. The local part of a distributed Entity write holds the
//! lock beside other local parts, taken in the message that carries its
//! `BEGIN`, so a registration write waits for the local parts committing
//! before it reads the Entities, and a local part begun after it waits until
//! it ends. PostgreSQL releases the lock once the commit of its holder is
//! visible, so whichever comes next reads what the one before committed. Each
//! tenant has a database of its own, which keys every advisory lock, so the
//! lock is the tenant's alone.
//!
//! An update locks its registration's row first and the claim lock after it.
//! Every other write takes the claim lock before any registration row, and the
//! context source change clock is the last lock a registration write takes, in
//! the statement it commits with. No write holding the claim lock waits on a
//! row an update holds: a local part writes no registration, a creation's
//! insert of an identifier whose row an update has only locked is refused at
//! once rather than waiting, and an update holding the claim lock writes only
//! the row it locked first. A write holding the clock never waits on the claim
//! lock, and a local part takes no clock, so the lock adds no deadlock. A
//! write waiting on the lock holds a connection, so a registration write
//! begins through the tenant's clock-writer share like every write that
//! queues on one lock, and every read it makes runs in its own transaction: a
//! holder waiting for a second connection could wait on the connections the
//! writes queued behind it hold.

use crate::csource_registration::registration_lookup::REGISTRATION_LOOKUP_PLANNING;
use andromeda_context_commit::registration_fence::ClaimOrder;
use andromeda_postgresql_seaquery::{
    advisory_lock::{LockSharing, TransactionLock},
    transaction::{Isolation, TransactionStart},
};
use andromeda_registration::store::registration_claim::RegistrationClaim;
use sea_query::SelectStatement;

/// The text the claim lock is keyed on, which the advisory lock functions
/// hash.
const CLAIM_LOCK_KEY: &str = "andromeda.csource_registration.claims";

/// The claim lock as a registration write that may make a proxied claim holds
/// it: alone.
const CLAIM_LOCK: TransactionLock = TransactionLock::new(CLAIM_LOCK_KEY, LockSharing::Exclusive);

/// How a registration write that may make `claim` begins.
///
/// A write that may make a proxied claim holds the claim lock alone. It reads
/// the claims of the others in its own transaction, so it begins under the
/// planning that lookup takes, and its other statements, each of which reads
/// the Entities a question names or reads or writes the rows of one
/// registration by its key, run under it too.
pub(super) fn write_start(claim: RegistrationClaim) -> TransactionStart {
    match claim {
        RegistrationClaim::Proxied => update_start().with_lock(CLAIM_LOCK),
        RegistrationClaim::Additive => TransactionStart::default(),
    }
}

/// How the update of a registration begins: without the claim lock, which it
/// takes through [`claim_statement`] once the registration it holds turns out
/// to claim, and under the planning the lookup of the other claims takes then.
pub(super) fn update_start() -> TransactionStart {
    REGISTRATION_LOOKUP_PLANNING.transaction_at(Isolation::ReadCommitted)
}

/// The statement an update takes the claim lock in, alone, once it has read
/// the registration it holds.
pub(super) fn claim_statement() -> SelectStatement {
    CLAIM_LOCK.statement()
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
    use crate::csource_registration::claim_lock::{claim_statement, local_part_start, update_start, write_start};
    use andromeda_context_commit::registration_fence::ClaimOrder;
    use andromeda_postgresql_seaquery::{
        advisory_lock::{LockSharing, TransactionLock},
        setting::Setting,
        statement_planning::StatementPlanning,
        transaction::{Isolation, TransactionStart},
    };
    use andromeda_registration::store::registration_claim::RegistrationClaim;
    use pretty_assertions::assert_eq;
    use sea_query::{PostgresQueryBuilder, Value};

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

    /// An update may claim once it has read its registration, and then looks
    /// the other claims up in its own transaction, so it begins under the
    /// lookup planning, without the lock.
    #[test]
    fn an_update_begins_under_the_lookup_planning_without_the_claim_lock() {
        assert_eq!(
            update_start(),
            TransactionStart::at(Isolation::ReadCommitted)
                .with_local(Setting::PlanCacheMode, "force_generic_plan")
                .with_local(Setting::MaxParallelWorkersPerGather, "0")
        );
    }

    /// The statement takes the same lock the creations take, alone.
    #[test]
    fn an_update_takes_the_claim_lock_alone_in_a_statement_of_its_own() {
        let (sql, values) = claim_statement().build(PostgresQueryBuilder);
        assert_eq!(sql, "SELECT pg_advisory_xact_lock(hashtext($1))");
        assert_eq!(values.0, vec![Value::from("andromeda.csource_registration.claims")]);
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
