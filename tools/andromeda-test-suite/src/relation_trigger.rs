//! Triggers a test puts on the relations of a tenant database, over direct connections to the broker's PostgreSQL
//! server with its administrative login.
//!
//! A [`StatementHold`] holds the broker's statements on chosen relations back at a chosen point, inside their
//! transactions, until the test releases them: the test takes an advisory lock and the triggers wait for it. A
//! [`RefusedInserts`] makes every insert into one relation fail. Each removes its triggers and function when it ends,
//! leaving the database as the broker built it.

use andromeda_postgresql_seaquery::{
    advisory_lock::try_advisory_lock_pair,
    command::Command,
    statement::Statement,
    test_trigger::{RowTriggerCreation, RowTriggerRemoval, TriggerAction, TriggerEvent, TriggerFunctionCreation, TriggerFunctionRemoval, TriggerTiming},
};
use sea_query::{Alias, Asterisk, Expr, ExprTrait, Func, Iden, Query, SelectStatement, TableName};
use sqlx::{Connection, PgConnection};
use tokio::{
    sync::oneshot,
    task::{JoinError, JoinHandle},
};
use url::Url;

/// The first key of the advisory lock a hold takes and its triggers wait for. One hold at a time per database, so a
/// fixed pair is enough.
const HOLD_CLASS: i32 = 1_600_000_017;
/// The second key of that lock.
const HOLD_OBJECT: i32 = 1;
/// The function a hold's triggers call.
const HOLD_FUNCTION: &str = "andromeda_test_hold";
/// The function a refusal's trigger calls.
const REFUSE_FUNCTION: &str = "andromeda_test_refuse";
/// The trigger a refusal puts on its relation.
const REFUSE_TRIGGER: &str = "andromeda_test_refuse_inserts";

/// Why a trigger could not be put on, waited for or taken off.
#[derive(Debug, thiserror::Error)]
pub enum RelationTriggerError {
    /// The tenant database could not be reached, or a statement failed.
    #[error("the tenant database refused a statement of the test trigger")]
    Server(#[from] sqlx::Error),
    /// The session holding the lock ended abnormally.
    #[error("the holding session ended abnormally")]
    Session(#[from] JoinError),
    /// The holding session ended before it took the lock, with no error to tell why.
    #[error("the holding session ended before it took its lock")]
    NotLocked,
    /// Another session already held the lock, so the hold would not hold anything back.
    #[error("another session already holds the lock of the hold")]
    LockTaken,
}

/// A statement of the broker a hold stops: the ones that change rows of `relation` by `event`, stopped at `timing`.
#[derive(Debug, Clone)]
pub struct HeldStatement {
    /// The relation whose rows the statement changes.
    relation: TableName,
    /// Whether it stops before or after the row changes.
    timing: TriggerTiming,
    /// The change of a row it stops at.
    event: TriggerEvent,
}

impl HeldStatement {
    /// The statements that change rows of `relation` by `event`, stopped at `timing`.
    pub fn new(relation: impl Into<TableName>, timing: TriggerTiming, event: TriggerEvent) -> HeldStatement {
        HeldStatement {
            relation: relation.into(),
            timing,
            event,
        }
    }
}

/// A session holding the lock the triggers of a hold wait for.
#[derive(Debug)]
pub struct StatementHold {
    /// The tenant database holding the triggers.
    database: Url,
    /// The statements held, in the order their triggers are numbered.
    held: Vec<HeldStatement>,
    /// Ends the hold.
    release: oneshot::Sender<()>,
    /// The holding session, answering how it ended.
    holder: JoinHandle<Result<(), sqlx::Error>>,
}

impl StatementHold {
    /// Takes the hold's lock in `database` and puts a trigger waiting for it on each of `held`, returning once every
    /// trigger is in place. From then on every one of those statements waits, inside its transaction, until
    /// [`StatementHold::release`].
    ///
    /// # Errors
    ///
    /// Returns [`RelationTriggerError`] when the database cannot be reached, the lock is already taken, or a trigger
    /// cannot be created.
    pub async fn seize(database: &Url, held: Vec<HeldStatement>) -> Result<StatementHold, RelationTriggerError> {
        let url = database.clone(); // clone: the holding session task owns its URL
        let (locked, locked_signal) = oneshot::channel();
        let (release, released) = oneshot::channel::<()>();
        let holder = tokio::spawn(async move {
            let mut connection = PgConnection::connect(url.as_str()).await?;
            let taken: bool = lock_statement().to_query_scalar().fetch_one(&mut connection).await?;
            if locked.send(taken).is_ok() && taken {
                // Released or dropped, the hold ends the same way.
                released.await.unwrap_or_default();
            }
            // A session-scoped advisory lock ends with its session.
            connection.close().await
        });
        match locked_signal.await {
            Ok(true) => {}
            Ok(false) => {
                holder.await??;
                return Err(RelationTriggerError::LockTaken);
            }
            Err(_never_locked) => {
                return match holder.await? {
                    Ok(()) => Err(RelationTriggerError::NotLocked),
                    Err(error) => Err(error.into()),
                };
            }
        }
        let mut connection = PgConnection::connect(database.as_str()).await?;
        TriggerFunctionCreation::new(
            Alias::new(HOLD_FUNCTION),
            TriggerAction::AwaitLock {
                class: HOLD_CLASS,
                object: HOLD_OBJECT,
            },
        )
        .to_query()
        .execute(&mut connection)
        .await?;
        for (n, statement) in held.iter().enumerate() {
            RowTriggerCreation::new(
                hold_trigger(n),
                statement.relation.clone(),
                statement.timing,
                statement.event,
                Alias::new(HOLD_FUNCTION),
            )
            .to_query()
            .execute(&mut connection)
            .await?;
        }
        connection.close().await?;
        Ok(StatementHold {
            database: database.clone(),
            held,
            release,
            holder,
        })
    }

    /// The broker sessions waiting for the hold's lock now: one for each held statement that reached its trigger.
    ///
    /// # Errors
    ///
    /// Returns [`RelationTriggerError::Server`] when the database cannot be read.
    pub async fn waiting(&self) -> Result<i64, RelationTriggerError> {
        let mut connection = PgConnection::connect(self.database.as_str()).await?;
        let waiting: i64 = waiting_statement().to_query_scalar().fetch_one(&mut connection).await?;
        connection.close().await?;
        Ok(waiting)
    }

    /// Releases the lock, so every held statement goes on, then takes the triggers and their function off.
    ///
    /// # Errors
    ///
    /// Returns [`RelationTriggerError`] when the holding session ended abnormally or a trigger cannot be dropped.
    pub async fn release(self) -> Result<(), RelationTriggerError> {
        // A session that already ended has nothing left to release.
        self.release.send(()).unwrap_or_default();
        self.holder.await??;
        let mut connection = PgConnection::connect(self.database.as_str()).await?;
        for (n, statement) in self.held.iter().enumerate() {
            RowTriggerRemoval::new(hold_trigger(n), statement.relation.clone())
                .to_query()
                .execute(&mut connection)
                .await?;
        }
        TriggerFunctionRemoval::new(Alias::new(HOLD_FUNCTION))
            .to_query()
            .execute(&mut connection)
            .await?;
        Ok(connection.close().await?)
    }
}

/// A trigger making every insert into one relation fail.
#[derive(Debug)]
pub struct RefusedInserts {
    /// The tenant database holding the trigger.
    database: Url,
    /// The relation whose inserts fail.
    relation: TableName,
}

impl RefusedInserts {
    /// Makes every insert into `relation` of `database` fail with `raise_exception` from now on.
    ///
    /// # Errors
    ///
    /// Returns [`RelationTriggerError::Server`] when the database cannot be reached or the trigger cannot be created.
    pub async fn install(database: &Url, relation: impl Into<TableName>) -> Result<RefusedInserts, RelationTriggerError> {
        let relation = relation.into();
        let mut connection = PgConnection::connect(database.as_str()).await?;
        TriggerFunctionCreation::new(Alias::new(REFUSE_FUNCTION), TriggerAction::Refuse)
            .to_query()
            .execute(&mut connection)
            .await?;
        RowTriggerCreation::new(
            Alias::new(REFUSE_TRIGGER),
            relation.clone(),
            TriggerTiming::Before,
            TriggerEvent::Insert,
            Alias::new(REFUSE_FUNCTION),
        )
        .to_query()
        .execute(&mut connection)
        .await?;
        connection.close().await?;
        Ok(RefusedInserts {
            database: database.clone(),
            relation,
        })
    }

    /// Lets inserts into the relation through again, taking the trigger and its function off.
    ///
    /// # Errors
    ///
    /// Returns [`RelationTriggerError::Server`] when the trigger cannot be dropped.
    pub async fn remove(self) -> Result<(), RelationTriggerError> {
        let mut connection = PgConnection::connect(self.database.as_str()).await?;
        RowTriggerRemoval::new(Alias::new(REFUSE_TRIGGER), self.relation)
            .to_query()
            .execute(&mut connection)
            .await?;
        TriggerFunctionRemoval::new(Alias::new(REFUSE_FUNCTION))
            .to_query()
            .execute(&mut connection)
            .await?;
        Ok(connection.close().await?)
    }
}

/// The `pg_locks` view, as far as a hold reads it.
#[derive(Iden, Clone, Copy)]
enum PgLocks {
    /// View name: `pg_locks`
    Table,
    /// `advisory` for an advisory lock
    Locktype,
    /// The first key of a two-key advisory lock
    Classid,
    /// The second key of a two-key advisory lock
    Objid,
    /// Whether the session holds the lock or waits for it
    Granted,
}

/// The name of the trigger a hold puts in place for its statement `n`.
fn hold_trigger(n: usize) -> Alias {
    Alias::new(format!("andromeda_test_hold_{n}"))
}

/// `SELECT pg_try_advisory_lock(class, object)`.
fn lock_statement() -> SelectStatement {
    Query::select().expr(try_advisory_lock_pair(HOLD_CLASS, HOLD_OBJECT)).to_owned()
}

/// `SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND classid = $1 AND objid = $2 AND NOT granted`.
fn waiting_statement() -> SelectStatement {
    Query::select()
        .expr(Func::count(Expr::col(Asterisk)))
        .from(PgLocks::Table)
        .and_where(Expr::col(PgLocks::Locktype).eq("advisory"))
        .and_where(Expr::col(PgLocks::Classid).eq(Expr::val(HOLD_CLASS).cast_as(Alias::new("oid"))))
        .and_where(Expr::col(PgLocks::Objid).eq(Expr::val(HOLD_OBJECT).cast_as(Alias::new("oid"))))
        .and_where(Expr::col(PgLocks::Granted).not())
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::relation_trigger::{lock_statement, waiting_statement};
    use googletest::prelude::*;
    use sea_query::PostgresQueryBuilder;

    #[gtest]
    fn the_hold_takes_its_two_key_lock_without_waiting() -> Result<()> {
        verify_that!(
            lock_statement().to_string(PostgresQueryBuilder),
            eq("SELECT pg_try_advisory_lock(1600000017, 1)")
        )
    }

    #[gtest]
    fn the_waiters_are_the_sessions_not_granted_the_hold_lock() -> Result<()> {
        verify_that!(
            waiting_statement().to_string(PostgresQueryBuilder),
            eq(
                "SELECT COUNT(*) FROM \"pg_locks\" WHERE \"locktype\" = 'advisory' AND \"classid\" = CAST(1600000017 AS oid) AND \
                \"objid\" = CAST(1 AS oid) AND (NOT \"granted\")"
            )
        )
    }
}
