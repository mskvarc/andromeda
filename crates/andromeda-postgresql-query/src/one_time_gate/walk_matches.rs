//! The matches the walks of a gated statement store, and the gates over how
//! many they are.

use crate::one_time_gate::{materialized, stored_count::StoredCount};
use sea_query::{Alias, Asterisk, CommonTableExpression, IntoIden, Query, SelectStatement, SimpleExpr, TableRef};

/// The CTE holding what one walk of a gated statement kept, its count stored
/// beside it as `<name>_count`, which every gate on the walk reads.
///
/// A statement that stores one walk whole and reads each walk's matches off
/// it stores the count alone ([`WalkMatches::counted_only`]), and its gates
/// read that count the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkMatches {
    /// `short_walk`: what the short walk kept, the first rows of the
    /// selection in page order that every filter keeps, at most as many as
    /// the page needs.
    Short,
    /// `continued_walk`: what the walks kept once the short walk fell short,
    /// the short walk's matches and then those of a bounded walk on past it,
    /// at most as many together as the page needs.
    Continued,
}

impl WalkMatches {
    /// `SELECT * FROM <name>`: every match the walk kept.
    #[must_use]
    pub fn rows(self) -> SelectStatement {
        Query::select().column(Asterisk).from(self.name()).take()
    }

    /// `<name> AS MATERIALIZED (<matches>)` and then `<name>_count AS
    /// MATERIALIZED (SELECT COUNT(*) AS "counted" FROM <name>)`.
    #[must_use]
    pub fn counted(self, matches: SelectStatement) -> [CommonTableExpression; 2] {
        [materialized(matches, self.name()), self.count().of(self.name())]
    }

    /// `<name>_count AS MATERIALIZED (SELECT COUNT(*) AS "counted" FROM
    /// (<matches>) AS <stem>_matches)`: how many rows `matches` yields,
    /// stored without the rows, which the statement reads from the walk it
    /// stores instead.
    #[must_use]
    pub fn counted_only(self, matches: SelectStatement) -> CommonTableExpression {
        let alias = match self {
            WalkMatches::Short => "short_matches",
            WalkMatches::Continued => "continued_matches",
        };
        self.count().of(TableRef::SubQuery(Box::new(matches), Alias::new(alias).into_iden()))
    }

    /// `(SELECT "counted" FROM <name>_count) >= <matches>`: the walk kept at
    /// least `matches`.
    #[must_use]
    pub fn at_least(self, matches: u64) -> SimpleExpr {
        self.count().at_least(matches)
    }

    /// `(SELECT "counted" FROM <name>_count) < <matches>`: the walk kept fewer
    /// than `matches`.
    #[must_use]
    pub fn fewer_than(self, matches: u64) -> SimpleExpr {
        self.count().fewer_than(matches)
    }

    /// `(SELECT "counted" < <below> AND "counted" >= <least> FROM
    /// <name>_count)`: the walk kept at least `least` and fewer than `below`,
    /// both read off one scan of the stored count.
    #[must_use]
    pub fn between(self, least: u64, below: u64) -> SimpleExpr {
        self.count().between(least, below)
    }

    /// The CTE's name.
    const fn name(self) -> &'static str {
        match self {
            WalkMatches::Short => "short_walk",
            WalkMatches::Continued => "continued_walk",
        }
    }

    /// The count of the walk's matches, stored as `<name>_count`.
    fn count(self) -> StoredCount {
        StoredCount::named(match self {
            WalkMatches::Short => "short_walk_count",
            WalkMatches::Continued => "continued_walk_count",
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::one_time_gate::walk_matches::WalkMatches;
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Asterisk, Query, UnionType, WithClause};

    /// The short walk's matches are read for their rows and counted once
    /// beside them; the walk on past them reads that count once for both of
    /// its gates, and the continued walk's matches are counted the same way.
    #[test]
    fn each_walk_stores_its_count_and_every_gate_reads_that_count() {
        let walked = || Query::select().column(Asterisk).from(Entities::Table).take();
        let [short, short_count] = WalkMatches::Short.counted(walked());
        let mut on = walked();
        on.and_where(WalkMatches::Short.between(21, 101));
        let mut continued = WalkMatches::Short.rows();
        continued.union(UnionType::All, on);
        let [continued, continued_count] = WalkMatches::Continued.counted(continued);
        let mut gated = WalkMatches::Short.rows();
        gated.and_where(WalkMatches::Short.at_least(101));
        let mut walked_on = WalkMatches::Continued.rows();
        walked_on
            .and_where(WalkMatches::Short.fewer_than(101))
            .and_where(WalkMatches::Continued.at_least(101));
        gated
            .union(UnionType::All, walked_on)
            .with_cte(WithClause::new().cte(short).cte(short_count).cte(continued).cte(continued_count).to_owned());
        assert_statement_snapshot!("walk-matches-each-walk-stores-its-count-and-every-gate-reads-that-count", gated);
    }

    /// A walk read off another stored walk stores its count alone, over its
    /// matches as a subquery of their own, and its gates read that count.
    #[test]
    fn a_walk_counted_alone_stores_no_matches_and_its_gates_read_the_count() {
        let walked = || Query::select().column(Asterisk).from(Entities::Table).limit(20).take();
        let short = WalkMatches::Short.counted_only(walked());
        let continued = WalkMatches::Continued.counted_only(walked());
        let gated = Query::select()
            .expr(WalkMatches::Short.at_least(20))
            .expr(WalkMatches::Continued.fewer_than(20))
            .with_cte(WithClause::new().cte(short).cte(continued).to_owned())
            .take();
        assert_statement_snapshot!("walk-matches-a-walk-counted-alone-stores-no-matches-and-its-gates-read-the-count", gated);
    }
}
