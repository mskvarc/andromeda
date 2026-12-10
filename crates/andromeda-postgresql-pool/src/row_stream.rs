//! The rows of one read statement, handed over as the server sends them.
//!
//! A read whose rows are consumed one group at a time holds no more of its
//! result than the group being consumed: the connection, its read lane permit
//! and the transaction the planning opens are held by the stream until its last
//! row has been read. A statement whose connection, taken without the probe,
//! turns out lost before its first row runs once more on a probed connection,
//! as a fetched statement does; once a row has been handed over, a failure is
//! the stream's.
//!
//! A stream dropped before its end closes its connection instead of returning
//! it to the pool. The server is still sending the rest of the result, and a
//! connection handed back would have to read all of it before it could run
//! another statement; a closed one makes the server stop at its next send, and
//! the read's transaction ends with it.

use crate::{
    connection_origin::{ConnectionOrigin, FailedStatement},
    planned_connection::PlannedConnection,
    rerun::Rerun,
};
use andromeda_postgresql_seaquery::statement::Statement;
use async_stream::try_stream;
use futures::{TryStreamExt, stream::BoxStream};
use sqlx::{PgConnection, Postgres, Transaction, pool::PoolConnection, postgres::PgRow};

/// The rows of one read statement, in the order the server sends them.
pub type RowStream = BoxStream<'static, Result<PgRow, sqlx::Error>>;

/// How far a read on a connection got.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReadProgress {
    /// The statement may still be sending rows.
    Open,
    /// Every row was read and the statement's transaction ended.
    Ended,
}

impl ReadProgress {
    /// What becomes of the connection of a read this far once the read lets
    /// go of it.
    const fn closing(self) -> Closing {
        match self {
            ReadProgress::Ended => Closing::Returned,
            ReadProgress::Open => Closing::Closed,
        }
    }
}

/// What becomes of a read's connection once the read lets go of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Closing {
    /// The connection goes back to its pool.
    Returned,
    /// The connection is closed.
    Closed,
}

/// A connection running one read, closed unless the read reached its end.
#[derive(Debug)]
struct OpenRead {
    /// The connection.
    connection: PoolConnection<Postgres>,
    /// How far the read got.
    progress: ReadProgress,
}

impl OpenRead {
    /// A read starting on `connection`.
    const fn new(connection: PoolConnection<Postgres>) -> OpenRead {
        OpenRead {
            connection,
            progress: ReadProgress::Open,
        }
    }

    /// The connection the read runs on.
    fn connection(&mut self) -> &mut PgConnection {
        &mut self.connection
    }

    /// Record that every row was read and the transaction ended.
    const fn ended(&mut self) {
        self.progress = ReadProgress::Ended;
    }
}

// A manual `Drop`: whether the connection is closed depends on how far the
// read got, which no derive can express.
impl Drop for OpenRead {
    fn drop(&mut self) {
        match self.progress.closing() {
            Closing::Returned => {}
            Closing::Closed => self.connection.close_on_drop(),
        }
    }
}

impl PlannedConnection {
    /// Run `statement`, which only reads, handing its rows over as the server
    /// sends them.
    ///
    /// The stream holds the connection and the read share's permit until it
    /// ends or is dropped; a stream dropped before its end closes the
    /// connection.
    ///
    /// The stream yields the driver's error when the statement fails or its
    /// transaction cannot begin, and then ends. A statement whose connection,
    /// taken without the probe, was lost before its first row yields the error
    /// of its run on a probed connection, or the error of its lost connection
    /// when no probed one was handed out within the share's acquire deadline.
    pub fn stream<S: Statement + 'static>(self, statement: S) -> RowStream {
        let PlannedConnection {
            connection,
            origin,
            permit,
            planning,
            pool,
            deadline,
        } = self;
        Box::pin(try_stream! {
            let _admitted = permit;
            let mut next = Some((connection, origin));
            while let Some((connection, origin)) = next.take() {
                let mut read = OpenRead::new(connection);
                let failure = 'read: {
                    let mut transaction: Option<Transaction<'_, Postgres>> = None;
                    let connection = read.connection();
                    let executor: &mut PgConnection = match origin.transaction(planning) {
                        None => connection,
                        Some(start) => match start.begin_on(connection).await {
                            Ok(begun) => transaction.insert(begun),
                            Err(failure) => break 'read Some(failure),
                        },
                    };
                    let mut rows = statement.to_query().fetch(executor);
                    match rows.try_next().await {
                        Err(failure) => break 'read Some(failure),
                        Ok(None) => {}
                        Ok(Some(row)) => {
                            yield row;
                            while let Some(row) = rows.try_next().await? {
                                yield row;
                            }
                        }
                    }
                    drop(rows);
                    drop(transaction);
                    None
                };
                match failure {
                    None => read.ended(),
                    Some(failure) => match origin.after_failure(&failure) {
                        FailedStatement::Returned => Err(failure)?,
                        FailedStatement::RunsAgain => {
                            drop(read);
                            tracing::debug!(error = %failure, ?origin, "a connection taken without the acquire probe was lost before the first row; its read runs again on a probed one");
                            next = Some((Rerun::new(&pool, deadline).probed().await.map_err(|_| failure)?, ConnectionOrigin::Probed));
                        }
                    },
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::row_stream::{Closing, ReadProgress};

    #[test]
    fn a_read_that_reached_its_end_returns_its_connection() {
        pretty_assertions::assert_eq!(ReadProgress::Ended.closing(), Closing::Returned);
    }

    #[test]
    fn a_read_let_go_of_before_its_end_closes_its_connection() {
        pretty_assertions::assert_eq!(ReadProgress::Open.closing(), Closing::Closed);
    }
}
