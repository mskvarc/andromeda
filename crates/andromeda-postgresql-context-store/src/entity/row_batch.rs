//! A batch of a page's rows, read into memory to be assembled together.
//!
//! The rows of a page arrive one Entity after another. A batch holds the rows
//! of whole Entities, so each is assembled whole, and the names of a batch are
//! looked up once for all of them. An Entity has no bound in bytes, so a batch
//! is held to a number of bytes and not of Entities.

use andromeda_postgresql_stored_values::entity_key::EntityKey;
use sqlx::{Row, ValueRef, postgres::PgRow};
use std::{mem::size_of, ops::Range};

/// The bytes of rows past which a batch takes no further Entity. The Entity
/// that reaches them is the batch's last, so a batch holds less than this and
/// one Entity's rows.
///
/// A page of 100 Entities of eight short Attributes stays within them.
const BATCH_BYTES: usize = 1024 * 1024;

/// The rows of whole Entities, `R` each, being gathered.
#[derive(Debug)]
pub(super) struct RowBatch<R> {
    /// The rows, those of one Entity after another.
    rows: Vec<R>,
    /// The bytes the rows take.
    bytes: usize,
    /// The Entity the last row belongs to.
    last: Option<EntityKey>,
    /// How many Entities the rows belong to.
    entities: usize,
}

impl<R> RowBatch<R> {
    /// A batch without a row.
    pub(super) const fn new() -> RowBatch<R> {
        RowBatch {
            rows: Vec::new(),
            bytes: 0,
            last: None,
            entities: 0,
        }
    }

    /// Whether a row of the Entity `key` belongs in this batch: any row does
    /// until the batch reaches its bytes, and past them only a row of the
    /// Entity it is reading.
    pub(super) fn admits(&self, key: EntityKey) -> bool {
        self.bytes < BATCH_BYTES || self.last == Some(key)
    }

    /// Add `row`, a row of the Entity `key` that takes `bytes`.
    pub(super) fn push(&mut self, key: EntityKey, row: R, bytes: usize) {
        if self.last != Some(key) {
            self.entities += 1;
        }
        self.rows.push(row);
        self.bytes = self.bytes.saturating_add(bytes);
        self.last = Some(key);
    }

    /// The rows gathered, those of one Entity after another.
    pub(super) fn rows(&self) -> &[R] {
        &self.rows
    }

    /// How many Entities the rows belong to: none for a batch without a row.
    pub(super) const fn entities(&self) -> usize {
        self.entities
    }
}

/// The memory `row` takes: the row itself, the place the driver keeps of each
/// of its values, and the bytes from its first value to its last, which it
/// keeps in one buffer as the server sent them.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when a value of the row cannot be reached.
pub(super) fn row_bytes(row: &PgRow) -> Result<usize, sqlx::Error> {
    let columns = 0..row.len();
    let sent = match (first_value(row, columns.clone())?, first_value(row, columns.rev())?) {
        (Some(first), Some(last)) => last.as_ptr_range().end.addr().saturating_sub(first.as_ptr().addr()),
        (None, _) | (_, None) => 0,
    };
    Ok(size_of::<PgRow>() + row.len() * size_of::<Option<Range<u32>>>() + sent)
}

/// The bytes of the first value of `row` in `columns` that is not null.
///
/// # Errors
///
/// Returns [`sqlx::Error`] when a value of the row cannot be reached.
fn first_value(row: &PgRow, columns: impl Iterator<Item = usize>) -> Result<Option<&[u8]>, sqlx::Error> {
    for column in columns {
        let value = row.try_get_raw(column)?;
        if !value.is_null() {
            return value.as_bytes().map(Some).map_err(sqlx::Error::Decode);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use crate::entity::row_batch::{BATCH_BYTES, RowBatch};
    use andromeda_postgresql_stored_values::entity_key::EntityKey;

    fn key(key: i64) -> EntityKey {
        EntityKey::try_from(key).expect("a positive key")
    }

    /// The batches `rows`, each an Entity and the bytes of one of its rows,
    /// are cut into, as the Entity of each row and the Entities counted.
    fn batches(rows: &[(i64, usize)]) -> Vec<(Vec<i64>, usize)> {
        let mut cut = vec![RowBatch::new()];
        for &(entity, bytes) in rows {
            if cut.last().is_some_and(|batch| !batch.admits(key(entity))) {
                cut.push(RowBatch::new());
            }
            cut.last_mut().expect("a batch is open").push(key(entity), entity, bytes);
        }
        cut.iter().map(|batch| (batch.rows().to_vec(), batch.entities())).collect()
    }

    #[test]
    fn a_batch_without_a_row_holds_no_entity() {
        assert_eq!(batches(&[]), vec![(vec![], 0)]);
    }

    #[test]
    fn a_page_within_the_bytes_of_a_batch_is_one_batch() {
        assert_eq!(batches(&[(3, 200), (3, 300), (1, 100), (2, 400)]), vec![(vec![3, 3, 1, 2], 3)]);
    }

    #[test]
    fn a_batch_ends_with_the_entity_that_reaches_its_bytes() {
        let half = BATCH_BYTES / 2;
        assert_eq!(batches(&[(1, half), (2, half), (3, half), (4, 1)]), vec![(vec![1, 2], 2), (vec![3, 4], 2)]);
    }

    #[test]
    fn an_entity_is_never_split_between_two_batches() {
        assert_eq!(
            batches(&[(1, 1), (2, BATCH_BYTES), (2, BATCH_BYTES), (2, 1), (3, 1)]),
            vec![(vec![1, 2, 2, 2], 2), (vec![3], 1)]
        );
    }

    #[test]
    fn entities_larger_than_a_batch_come_one_to_a_batch() {
        assert_eq!(
            batches(&[(1, BATCH_BYTES), (2, BATCH_BYTES), (3, BATCH_BYTES)]),
            vec![(vec![1], 1), (vec![2], 1), (vec![3], 1)]
        );
    }
}
