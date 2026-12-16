//! The rows of one read statement still to be handed over, which their reader
//! can read out whole to end the read before it asks the read's pool for
//! another connection.
//!
//! A [`RowStream`] holds its connection until its last row has been read, so a
//! reader that needs a second connection of the same pool between two of its
//! rows would wait for the one it holds. Reading the rest of the result into
//! memory ends the read and returns its connection first; the rows still
//! reach the reader one at a time, in the order the server sent them.

use crate::row_stream::RowStream;
use futures::TryStreamExt;
use sqlx::postgres::PgRow;
use std::collections::VecDeque;

/// The rows of one read statement not yet handed over.
pub enum UnreadRows {
    /// Arriving on the read's connection, which the read holds until its last
    /// row has been read.
    Arriving(RowStream),
    /// Read out whole: the read has ended and its connection is back in its
    /// pool.
    Held(VecDeque<PgRow>),
}

impl UnreadRows {
    /// The next row, or `None` once every row has been handed over.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the read fails, after which the rows
    /// end.
    pub async fn next(&mut self) -> Result<Option<PgRow>, sqlx::Error> {
        match self {
            UnreadRows::Arriving(rows) => rows.try_next().await,
            UnreadRows::Held(rows) => Ok(rows.pop_front()),
        }
    }

    /// Read every row still arriving into memory, so the read has ended and
    /// handed its connection back to its pool by the time this returns.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the read fails, after which the rows
    /// end.
    pub async fn release(&mut self) -> Result<(), sqlx::Error> {
        if let UnreadRows::Arriving(rows) = self {
            let held = rows.try_collect::<VecDeque<PgRow>>().await?;
            *self = UnreadRows::Held(held);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{row_stream::RowStream, unread_rows::UnreadRows};
    use futures::stream;
    use std::{
        collections::VecDeque,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    /// A read that fails after its rows end, and records whether it ran to
    /// that end.
    fn failing_after_its_rows(ended: &Arc<AtomicBool>) -> RowStream {
        let ended = Arc::clone(ended);
        Box::pin(stream::once(async move {
            ended.store(true, Ordering::SeqCst);
            Err(sqlx::Error::PoolTimedOut)
        }))
    }

    #[tokio::test]
    async fn a_release_reads_the_read_to_its_end_before_it_returns() {
        let ended = Arc::new(AtomicBool::new(false));
        let mut rows = UnreadRows::Arriving(failing_after_its_rows(&ended));
        assert!(!ended.load(Ordering::SeqCst));
        let released = rows.release().await;
        assert!(matches!(released, Err(sqlx::Error::PoolTimedOut)), "{released:?}");
        assert!(ended.load(Ordering::SeqCst), "the read ran to its end");
    }

    #[tokio::test]
    async fn rows_read_out_end_with_no_row_and_release_again_without_a_read() {
        let mut rows = UnreadRows::Arriving(Box::pin(stream::empty()));
        assert!(rows.release().await.is_ok());
        assert!(matches!(rows, UnreadRows::Held(ref held) if held.is_empty()));
        assert!(rows.release().await.is_ok());
        assert!(matches!(rows.next().await, Ok(None)));
        let mut held = UnreadRows::Held(VecDeque::new());
        assert!(matches!(held.next().await, Ok(None)));
    }
}
