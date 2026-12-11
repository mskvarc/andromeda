//! Beginning a transaction in the mode its statements need.
//!
//! The isolation level and the transaction-scoped settings travel with the
//! `BEGIN` in one round trip, so the transaction never runs a statement
//! before its mode is in force, and the connection leaves it with the
//! settings it had.

use crate::{
    command::rendering::RenderedCommand,
    setting::{Setting, SettingAssignment, SettingScope},
};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool, Postgres, SqlSafeStr, Transaction, pool::PoolConnection};
use std::iter;

/// The isolation level a transaction runs at.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Isolation {
    /// Each statement reads the data committed before it began: the server
    /// default.
    #[default]
    ReadCommitted,
    /// Every statement reads one snapshot, taken at the first one.
    RepeatableRead,
}

/// What a transaction may do to the data it reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TransactionAccess {
    /// It may write: the server default.
    #[default]
    ReadWrite,
    /// It only reads, and the server refuses any write it attempts.
    ReadOnly,
}

/// How a transaction begins: its isolation level, its access mode and the
/// settings in force for it alone.
///
/// The default is the plain `BEGIN`: the server's default isolation and
/// access mode, and no setting of its own.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TransactionStart {
    /// The isolation level.
    isolation: Isolation,
    /// Whether the transaction may write.
    access: TransactionAccess,
    /// The `SET LOCAL` assignments made before its first statement.
    settings: Vec<SettingAssignment>,
}

impl TransactionStart {
    /// A transaction at `isolation` that may write, with no setting of its
    /// own.
    #[must_use]
    pub const fn at(isolation: Isolation) -> TransactionStart {
        TransactionStart {
            isolation,
            access: TransactionAccess::ReadWrite,
            settings: Vec::new(),
        }
    }

    /// The same start, its transaction given `access`.
    #[must_use]
    pub const fn with_access(mut self, access: TransactionAccess) -> TransactionStart {
        self.access = access;
        self
    }

    /// The same start, with `setting` at `value` for the transaction alone.
    #[must_use]
    pub fn with_local(mut self, setting: Setting, value: &str) -> TransactionStart {
        self.settings.push(SettingAssignment::new(setting, value, SettingScope::Transaction));
        self
    }

    /// Begin the transaction on `connection`.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the transaction cannot begin or a
    /// setting cannot be applied.
    pub async fn begin_on<'connection>(&self, connection: &'connection mut PgConnection) -> Result<Transaction<'connection, Postgres>, sqlx::Error> {
        connection.begin_with(AssertSqlSafe(self.rendered())).await
    }

    /// Begin the transaction on `connection`, which the transaction holds
    /// until it ends and then hands back to its pool.
    ///
    /// A `BEGIN` that fails drops `connection`, which goes back to its pool
    /// with the rollback the failed start queued.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the transaction cannot begin or a
    /// setting cannot be applied.
    pub async fn begin_holding(&self, connection: PoolConnection<Postgres>) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        Transaction::begin(connection, Some(AssertSqlSafe(self.rendered()).into_sql_str())).await
    }

    /// Begin the transaction on a connection of `pool`, which the pool probes
    /// or opens as it hands it out.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when no connection is handed out in time,
    /// the transaction cannot begin or a setting cannot be applied.
    pub async fn begin_in(&self, pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        pool.begin_with(AssertSqlSafe(self.rendered())).await
    }

    /// Begin the transaction on `connection` with no guard ending it: the
    /// caller ends it with [`commit_opened`], or closes the connection, which
    /// ends it on the server. A connection whose transaction is still open
    /// never goes back to its pool.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the transaction cannot begin or a
    /// setting cannot be applied; the connection may then be in a failed
    /// transaction, and is closed rather than returned.
    pub async fn open_on(&self, connection: &mut PgConnection) -> Result<(), sqlx::Error> {
        sqlx::raw_sql(AssertSqlSafe(self.rendered())).execute(connection).await.map(drop)
    }
}

/// Commit the transaction [`TransactionStart::open_on`] began on
/// `connection`.
///
/// # Errors
///
/// Returns the driver's error when the commit fails.
pub async fn commit_opened(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::raw_sql(AssertSqlSafe(COMMIT)).execute(connection).await.map(drop)
}

/// The command that ends a transaction keeping what it did.
const COMMIT: &str = "COMMIT";

impl RenderedCommand for TransactionStart {
    fn rendered(&self) -> String {
        let isolation = match self.isolation {
            Isolation::ReadCommitted => None,
            Isolation::RepeatableRead => Some("ISOLATION LEVEL REPEATABLE READ"),
        };
        let access = match self.access {
            TransactionAccess::ReadWrite => None,
            TransactionAccess::ReadOnly => Some("READ ONLY"),
        };
        let modes = [isolation, access].into_iter().flatten().collect::<Vec<_>>();
        let begin = match modes.as_slice() {
            [] => "BEGIN".to_owned(),
            [_, ..] => format!("BEGIN {}", modes.join(", ")),
        };
        iter::once(begin)
            .chain(self.settings.iter().map(SettingAssignment::rendered))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        command::rendering::RenderedCommand,
        setting::Setting,
        transaction::{Isolation, TransactionAccess, TransactionStart},
    };
    use pretty_assertions::assert_eq;

    #[test]
    fn the_default_start_is_the_plain_begin() {
        assert_eq!(TransactionStart::default().rendered(), "BEGIN");
    }

    #[test]
    fn a_repeatable_read_transaction_names_its_isolation_in_the_begin() {
        assert_eq!(
            TransactionStart::at(Isolation::RepeatableRead).rendered(),
            "BEGIN ISOLATION LEVEL REPEATABLE READ"
        );
    }

    #[test]
    fn a_read_only_transaction_names_its_access_mode_in_the_begin() {
        assert_eq!(
            TransactionStart::at(Isolation::ReadCommitted)
                .with_access(TransactionAccess::ReadOnly)
                .rendered(),
            "BEGIN READ ONLY"
        );
    }

    /// The SQL standard separates successive transaction modes with commas.
    #[test]
    fn a_read_only_repeatable_read_transaction_names_both_modes() {
        assert_eq!(
            TransactionStart::at(Isolation::RepeatableRead)
                .with_access(TransactionAccess::ReadOnly)
                .with_local(Setting::PlanCacheMode, "force_generic_plan")
                .rendered(),
            "BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY; SET LOCAL plan_cache_mode = 'force_generic_plan'"
        );
    }

    #[test]
    fn a_transaction_that_may_write_names_no_access_mode() {
        assert_eq!(
            TransactionStart::at(Isolation::RepeatableRead)
                .with_access(TransactionAccess::ReadWrite)
                .rendered(),
            "BEGIN ISOLATION LEVEL REPEATABLE READ"
        );
    }

    #[test]
    fn transaction_settings_follow_the_begin_in_one_command() {
        assert_eq!(
            TransactionStart::at(Isolation::ReadCommitted)
                .with_local(Setting::PlanCacheMode, "force_custom_plan")
                .rendered(),
            "BEGIN; SET LOCAL plan_cache_mode = 'force_custom_plan'"
        );
    }
}
