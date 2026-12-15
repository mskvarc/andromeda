//! Which commit a stored notification event records the instant of.

use andromeda_context_commit::store_instant::StoreInstant;
use andromeda_postgresql_seaquery::{clock::now, statement_arguments::StatementArguments, statement_slot::Slot};
use sea_query::SimpleExpr;

/// The commit that made the change a notification event describes.
///
/// A delivery compares that commit's instant with the instant its
/// Subscription last became active, both read from the store's clock, so a
/// change committed while the Subscription was paused is never delivered once
/// it is active again (clause 5.8.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventCommit {
    /// The transaction inserting the event is the one that made the change.
    ThisTransaction,
    /// A replay queues the event of a change an earlier commit made, at this
    /// instant.
    Earlier(StoreInstant),
}

impl EventCommit {
    /// Supply the instant the `committed_at` column is written with to a
    /// run, where a run supplies one, and return what stands for it.
    pub(crate) fn supplied(self, arguments: &mut StatementArguments<'_>) -> CommittedAt {
        match self {
            EventCommit::ThisTransaction => CommittedAt::ThisTransaction,
            EventCommit::Earlier(at) => CommittedAt::Earlier(arguments.value(at.get())),
        }
    }
}

/// What a statement writes the `committed_at` column with: part of the
/// statement's shape, since the transaction timestamp is spelled in its text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum CommittedAt {
    /// The inserting transaction's timestamp.
    ThisTransaction,
    /// The instant of an earlier commit, supplied in this slot.
    Earlier(Slot),
}

impl CommittedAt {
    /// The expression the `committed_at` column is written with.
    pub(crate) fn expr(self) -> SimpleExpr {
        match self {
            CommittedAt::ThisTransaction => now(),
            CommittedAt::Earlier(slot) => slot.expr(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::notification_delivery::event_commit::EventCommit;
    use andromeda_context_commit::store_instant::StoreInstant;
    use andromeda_postgresql_seaquery::{externally_bound::ExternallyBound, statement_arguments::StatementArguments, statement_snapshot::SnapshotStatement};
    use chrono::{DateTime, Utc};
    use sea_query::{Query, Value};

    fn rendered(commit: EventCommit) -> (String, Vec<Option<Value>>) {
        let mut arguments = StatementArguments::default();
        let committed_at = commit.supplied(&mut arguments);
        ExternallyBound::new(Query::select().expr(committed_at.expr()).take(), arguments).snapshot_parts()
    }

    #[test]
    fn an_event_of_this_transaction_takes_its_transaction_timestamp() {
        pretty_assertions::assert_eq!(rendered(EventCommit::ThisTransaction), ("SELECT NOW()".to_owned(), Vec::new()));
    }

    #[test]
    fn an_event_of_an_earlier_commit_keeps_that_commits_instant() {
        let at = DateTime::<Utc>::UNIX_EPOCH;
        pretty_assertions::assert_eq!(
            rendered(EventCommit::Earlier(StoreInstant::new(at))),
            ("SELECT $1".to_owned(), vec![Some(Value::ChronoDateTimeUtc(Some(at)))])
        );
    }
}
