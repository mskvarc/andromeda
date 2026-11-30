//! The identifiers a page reading an index's candidates reaches.
//!
//! An in-memory index names the candidates of a geo page from where the page
//! starts, in the order it is read, every one or a prefix of them
//! ([`OrderedCandidates`]). The matches it cannot name, those of the
//! `datasetId` instances, are read within the same reach, so the page merges
//! two answers that cover the same identifiers: past the page's cursor, and
//! up to the last candidate when the index named a prefix. Identifiers compare
//! by their bytes, the `"C"` collation they are stored under.

use andromeda_ngsi_ld_query::{
    cursor::PageCursor,
    geo::default_location_narrowing::{CandidateExtent, OrderedCandidates},
    page_window::PageStart,
    read_order::ReadOrder,
};
use andromeda_postgresql_seaquery::literal::false_literal;
use sea_query::{Condition, Expr as SeaExpr, ExprTrait, SimpleExpr};

/// The identifiers a page starting at `start` reaches through `candidates`.
#[derive(Debug, Clone, Copy)]
pub struct IdentifierReach<'a> {
    /// Where the page starts.
    start: &'a PageStart,
    /// The candidates the index named from there.
    candidates: &'a OrderedCandidates,
}

impl<'a> IdentifierReach<'a> {
    /// The reach of a page starting at `start` through `candidates`.
    #[must_use]
    pub const fn new(start: &'a PageStart, candidates: &'a OrderedCandidates) -> IdentifierReach<'a> {
        IdentifierReach { start, candidates }
    }

    /// `id` within the reach: past the page's cursor, and up to the last
    /// candidate of a prefix in the order the page is read. A prefix naming
    /// no candidate reaches nothing.
    #[must_use]
    pub fn condition(&self, id: &SimpleExpr) -> Condition {
        let past_cursor = match self.start {
            PageStart::Cursor(Some(PageCursor::After(boundary))) => Some(id.clone().gt(SeaExpr::val(boundary.to_string()))),
            PageStart::Cursor(Some(PageCursor::Before(boundary))) => Some(id.clone().lt(SeaExpr::val(boundary.to_string()))),
            PageStart::Offset(_) | PageStart::Cursor(None | Some(PageCursor::End)) => None,
        };
        let within_prefix = match (self.candidates.extent(), self.candidates.last(), self.candidates.order()) {
            (CandidateExtent::Complete, _, _) => None,
            (CandidateExtent::Prefix, None, _) => Some(false_literal()),
            (CandidateExtent::Prefix, Some(last), ReadOrder::Ascending) => Some(id.clone().lte(SeaExpr::val(last.to_string()))),
            (CandidateExtent::Prefix, Some(last), ReadOrder::Descending) => Some(id.clone().gte(SeaExpr::val(last.to_string()))),
        };
        Condition::all().add_option(past_cursor).add_option(within_prefix)
    }
}

#[cfg(test)]
mod tests {
    use crate::identifier_reach::IdentifierReach;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        geo::default_location_narrowing::{CandidateExtent, OrderedCandidates},
        page_window::PageStart,
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query};

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a well-formed URI")
    }

    fn rendered(start: &PageStart, candidates: &OrderedCandidates) -> String {
        let id = Expr::col(Alias::new("id"));
        Query::select()
            .column(Alias::new("id"))
            .cond_where(IdentifierReach::new(start, candidates).condition(&id))
            .to_owned()
            .to_string(PostgresQueryBuilder)
    }

    #[test]
    fn complete_candidates_from_the_first_identifier_reach_every_identifier() {
        let start = PageStart::Offset(0);
        let complete = OrderedCandidates::new(vec![uri("urn:ngsi-ld:V:1")], &start, CandidateExtent::Complete);
        assert_eq!(rendered(&start, &complete), r#"SELECT "id" WHERE TRUE"#);
    }

    #[test]
    fn complete_candidates_past_a_cursor_reach_every_identifier_past_it() {
        let start = PageStart::Cursor(Some(PageCursor::After(uri("urn:ngsi-ld:V:1"))));
        let complete = OrderedCandidates::new(vec![uri("urn:ngsi-ld:V:2")], &start, CandidateExtent::Complete);
        assert_eq!(rendered(&start, &complete), r#"SELECT "id" WHERE "id" > 'urn:ngsi-ld:V:1'"#);
    }

    #[test]
    fn a_prefix_past_a_cursor_reaches_its_last_candidate() {
        let start = PageStart::Cursor(Some(PageCursor::After(uri("urn:ngsi-ld:V:1"))));
        let prefix = OrderedCandidates::new(vec![uri("urn:ngsi-ld:V:2"), uri("urn:ngsi-ld:V:3")], &start, CandidateExtent::Prefix);
        assert_eq!(
            rendered(&start, &prefix),
            r#"SELECT "id" WHERE "id" > 'urn:ngsi-ld:V:1' AND "id" <= 'urn:ngsi-ld:V:3'"#
        );
    }

    #[test]
    fn a_backward_prefix_reaches_down_to_its_last_candidate() {
        let start = PageStart::Cursor(Some(PageCursor::Before(uri("urn:ngsi-ld:V:4"))));
        let prefix = OrderedCandidates::new(vec![uri("urn:ngsi-ld:V:3"), uri("urn:ngsi-ld:V:2")], &start, CandidateExtent::Prefix);
        assert_eq!(
            rendered(&start, &prefix),
            r#"SELECT "id" WHERE "id" < 'urn:ngsi-ld:V:4' AND "id" >= 'urn:ngsi-ld:V:2'"#
        );
    }
}
