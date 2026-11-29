//! The index entries a leading read of a gated page counts, stored as the
//! one row its gates read.

use crate::one_time_gate::{bounded, ordinal_name, stored_count::StoredCount};
use sea_query::{Alias, CommonTableExpression, Iden, IntoIden, SelectStatement, SimpleExpr, TableRef};
use std::num::NonZeroUsize;

/// The CTE holding how many index entries one leading read counts, up to one
/// more than its bound, as its one row.
///
/// A statement names each leading read by its place in the order it tries
/// them, the first `entries` and every later one `entries_<n>`. The entries
/// are only ever counted, so only the CTE's own gates read it, and no gate
/// that counts rows can name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexEntries {
    /// The read's place in the order the statement tries them, the first 1.
    ordinal: NonZeroUsize,
    /// The most entries the read's gates admit. The count stops one past it.
    bound: u64,
}

impl IndexEntries {
    /// The entries of the leading read at `position` in the order a statement
    /// tries them, the first at 0, counted up to one past `bound`.
    #[must_use]
    pub const fn at(position: usize, bound: u64) -> IndexEntries {
        IndexEntries {
            ordinal: NonZeroUsize::MIN.saturating_add(position),
            bound,
        }
    }

    /// `<name> AS MATERIALIZED (SELECT COUNT(*) AS "counted" FROM (<entries>
    /// LIMIT <bound> + 1) AS "bounded")`: how many entries `entries` yields,
    /// counted once however many gates read it.
    #[must_use]
    pub fn counted(self, entries: SelectStatement) -> CommonTableExpression {
        self.count()
            .of(TableRef::SubQuery(Box::new(bounded(entries, self.bound)), BoundedEntries.into_iden()))
    }

    /// `(SELECT "counted" FROM <name>) <= <bound>`: the read's entries number
    /// at most the bound.
    #[must_use]
    pub fn within(self) -> SimpleExpr {
        self.count().at_most(self.bound)
    }

    /// `(SELECT "counted" FROM <name>) > <bound>`: the read stopped one entry
    /// past the bound.
    #[must_use]
    pub fn beyond(self) -> SimpleExpr {
        self.count().more_than(self.bound)
    }

    /// The CTE's name.
    fn iden(self) -> Alias {
        ordinal_name("entries", self.ordinal)
    }

    /// The count the CTE stores as its one row.
    fn count(self) -> StoredCount {
        StoredCount::named(self.iden())
    }
}

/// Alias `bounded`: the entries an [`IndexEntries`] CTE counts, read up to one
/// past its bound.
#[derive(Iden, Clone, Copy)]
#[iden = "bounded"]
struct BoundedEntries;

#[cfg(test)]
mod tests {
    use crate::one_time_gate::index_entries::IndexEntries;
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use pretty_assertions::assert_eq;
    use sea_query::{Asterisk, Iden, Query, WithClause};

    #[test]
    fn each_leading_read_has_its_own_entries() {
        assert_eq!(
            [0, 1].map(|position| IndexEntries::at(position, 1000).iden().unquoted().to_owned()),
            ["entries", "entries_2"]
        );
    }

    #[test]
    fn a_leading_read_stores_its_count_and_every_gate_reads_that_count() {
        let entries = IndexEntries::at(0, 1000);
        let read = Query::select().column(Asterisk).from(Entities::Table).take();
        let gated = Query::select()
            .expr(entries.within())
            .expr(entries.beyond())
            .with_cte(WithClause::new().cte(entries.counted(read)).to_owned())
            .take();
        assert_statement_snapshot!("one-time-gate-a-leading-read-stores-its-count-and-every-gate-reads-that-count", gated);
    }
}
