//! A connection running a read, closed rather than returned to its pool unless
//! the read reached its end.
//!
//! A read dropped before its end may leave the server sending the rest of a
//! result, or a transaction open: a connection handed back would have to read
//! all of it, or would carry the transaction to its next holder, while a
//! closed one makes the server stop at its next send and end the transaction.

use sqlx::{PgConnection, Postgres, pool::PoolConnection};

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
pub(crate) struct OpenRead {
    /// The connection.
    connection: PoolConnection<Postgres>,
    /// How far the read got.
    progress: ReadProgress,
}

impl OpenRead {
    /// A read starting on `connection`.
    pub(crate) const fn new(connection: PoolConnection<Postgres>) -> OpenRead {
        OpenRead {
            connection,
            progress: ReadProgress::Open,
        }
    }

    /// The connection the read runs on.
    pub(crate) fn connection(&mut self) -> &mut PgConnection {
        &mut self.connection
    }

    /// Record that every row was read and the transaction ended.
    pub(crate) const fn ended(&mut self) {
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

#[cfg(test)]
mod tests {
    use crate::open_read::{Closing, ReadProgress};

    #[test]
    fn a_read_that_reached_its_end_returns_its_connection() {
        pretty_assertions::assert_eq!(ReadProgress::Ended.closing(), Closing::Returned);
    }

    #[test]
    fn a_read_let_go_of_before_its_end_closes_its_connection() {
        pretty_assertions::assert_eq!(ReadProgress::Open.closing(), Closing::Closed);
    }
}
