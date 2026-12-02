//! The page of an entity query filtered by a geo-query whose candidates an
//! in-memory spatial index named (clause 4.10), read in identifier order
//! (clause 5.5.9) with no total on its rows.
//!
//! The index names the first candidates of the selection's types past where
//! the page starts, in the order the page is read: the Entities whose default
//! `location` instance has a box meeting the geo-query's reach, every one or a
//! prefix of them ([`OrderedCandidates`]). The page reads them in one
//! statement:
//!
//! 1. the candidates, bound as one `text[]`, and the identifiers of the
//!    Entities of the selection's types one of whose `location` instances
//!    carrying a `datasetId` meets the geo-query, which the index cannot name,
//!    read within the same reach ([`IdentifierReach`]);
//! 2. sorted by identifier behind `OFFSET 0`, the statement's one sort;
//! 3. each looked up in `entities` through its unique identifier index, kept
//!    when the selectors hold, and probed for the geo-query and `q` and tested
//!    for `attrs`, the projected members and `scopeQ` behind fences, as the
//!    walks of a geo page probe and test what they visit ([`named_walk`]). The
//!    page stops once it is full.
//!
//! Among 200 000 located Entities of three types, the pages of 100 stations
//! within 500 m of a point, of buildings in a block of 0.01°, of vehicles in a
//! viewport of 0.05° and of Bremen footprints in a block take 0.5 to 1.0 ms
//! this way, planning included, where the geo page reads its own box hits in
//! 1.2 to 1.9 ms. The statement takes one access path whatever is bound, so it
//! is planned once per connection as the geo page is
//! ([`gated_page_planning`](crate::gated_page_planning::gated_page_planning)),
//! which saves 0.4 to 0.5 ms of planning a request, and runs without parallel
//! workers, on the sessions a keyed page planned that way runs on. It reads
//! the reference geometry once per execution, as every statement so planned
//! does
//! ([`ReferenceReading::under`](andromeda_postgresql_query::geo_reference::ReferenceReading::under)).
//! A `scopeQ` or a Linked Entity hop in `q` is planned with its values, as
//! the geo page plans it.
//!
//! The candidates of a page continued past a cursor name no Entity before it,
//! so this page alone reads them. Its total, which counts every match, reads
//! the spatial index as every other reader of the geo-query does
//! ([`OrderedCandidates::looked_up`]).
//!
//! A page cut from a prefix reads every match up to and including the
//! prefix's last candidate and none past it: a match past it is read by
//! neither of its reads. The page says so ([`ReadThrough::LastCandidate`]),
//! and the service that narrowed it continues a page that comes back short
//! from the index past that candidate, rather than the store reading it again
//! without the narrowing.

use crate::{
    entity_conditions::{GeoFilter, QFilter},
    entity_page::ProjectedPage,
    gated_page::PageSource,
    geo_page::{geo_page_query, geo_probe, walked_q},
    page_walk::named_walk,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    geo::{
        compiled_geo_query::CompiledGeoQuery,
        default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
        read_through::ReadThrough,
    },
    page_window::PageWindow,
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{
    error::RenderError,
    geo_predicate::dataset_location_matches,
    identifier_reach::IdentifierReach,
    selected_types::SelectedTypes,
};
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::{
    cast::cast,
    collation::{PostgresCollation, collate},
    pg_type::PostgresType,
    unnest::unnest_of,
};
use sea_query::{Expr, Iden, Order, Query, SelectStatement, SimpleExpr, UnionType};

/// The identifiers the page reads before it sorts them: the candidates and
/// the `datasetId` matches.
#[derive(Iden, Clone, Copy)]
#[iden = "index_named"]
struct IndexNamed;

/// A geo-query and the candidates an in-memory index named for its page.
pub(crate) struct IndexedGeoCandidates<'q> {
    /// The geo-query each named Entity is probed for.
    pub(crate) geo: &'q CompiledGeoQuery,
    /// The candidates, from where the page starts in the order it is read.
    pub(crate) candidates: &'q OrderedCandidates,
}

impl IndexedGeoCandidates<'_> {
    /// How far the page cut from these candidates reaches through the
    /// matches: through the last one of a prefix, past which it reads none.
    pub(crate) const fn read_through(&self) -> ReadThrough {
        match self.candidates.extent() {
            CandidateExtent::Complete => ReadThrough::EveryMatch,
            CandidateExtent::Prefix => ReadThrough::LastCandidate,
        }
    }
}

/// The candidates an index named for the query's geo-query, when a page over
/// `window` whose total `count` asks for can be a geo page
/// ([`geo_page_query`]) and the selection holds them.
pub(crate) fn indexed_geo_candidates<'q>(query: &'q CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Option<IndexedGeoCandidates<'q>> {
    let geo = geo_page_query(query, window, count)?;
    match &query.selection.default_location {
        DefaultLocationNarrowing::Candidates(candidates) => Some(IndexedGeoCandidates { geo, candidates }),
        DefaultLocationNarrowing::Unnarrowed => None,
    }
}

/// The projected page of `source` cut from the Entities `indexed` names and
/// the `datasetId` matches within their reach, and the order its rows come
/// back in.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn indexed_geo_page(source: &PageSource<'_>, indexed: &IndexedGeoCandidates<'_>) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let reach = IdentifierReach::new(&source.window.start, indexed.candidates);
    let types = SelectedTypes::of(&source.query.selection, &source.names.types);
    let dataset = dataset_location_matches(indexed.geo, source.rows, &source.names.attributes, types.as_ref(), &reach, source.reading)?;
    let q = source.query.selection.q.as_ref().map(|q| walked_q(source, q));
    let probe = geo_probe(source, indexed.geo, q)?;
    let conditions = source.conditions(QFilter::Omitted, GeoFilter::Omitted)?;
    let read_order = source.window.start.read_order();
    let page = named_walk(source, conditions, probe, named(indexed.candidates, dataset, read_order))?;
    Ok((page, read_order))
}

/// `SELECT "id" …` of every identifier among `candidates` and `dataset`, each
/// once, sorted in `read_order` behind `OFFSET 0`.
fn named(candidates: &OrderedCandidates, dataset: Option<SelectStatement>, read_order: ReadOrder) -> SelectStatement {
    let ids: Vec<String> = candidates.ids().iter().map(ToString::to_string).collect();
    let bound = SimpleExpr::from(unnest_of(cast(Expr::val(ids), PostgresType::TextArray)));
    let mut union = Query::select();
    union.expr_as(collate(bound, &PostgresCollation::byte_order()), Entities::Id);
    if let Some(dataset) = dataset {
        union.union(UnionType::Distinct, dataset);
    }
    let order = match read_order {
        ReadOrder::Ascending => Order::Asc,
        ReadOrder::Descending => Order::Desc,
    };
    Query::select()
        .column((IndexNamed, Entities::Id))
        .from_subquery(union.take(), IndexNamed)
        .order_by((IndexNamed, Entities::Id), order)
        .offset(0)
        .take()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::PageAnswer,
        entity_total::EntityTotal,
        geo_page_fixtures::{built, filtered, first_page, iri, sensors_within_square},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        cursor::PageCursor,
        entity::compiled::CompiledEntityQuery,
        geo::{
            default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
            read_through::ReadThrough,
        },
        page_window::{PageStart, PageWindow},
        read_order::ReadOrder,
    };
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning};
    use pretty_assertions::{assert_eq, assert_ne};
    use sea_query::{PostgresQueryBuilder, SelectStatement};

    /// An equality the value indexes answer.
    const FAILING: &str = "\"https://example.com/status\"==\"fail\"";

    /// The Sensors `urn:ngsi-ld:Sensor:s<n>` for each `n`.
    fn sensors(numbers: impl IntoIterator<Item = usize>) -> Vec<Identifier> {
        numbers
            .into_iter()
            .map(|n| format!("urn:ngsi-ld:Sensor:s{n:03}").parse().expect("a well-formed URI"))
            .collect()
    }

    /// `query` narrowed to the candidates `ids`, read from where a page
    /// starting at `start` starts, every one or a prefix as `extent` says.
    fn narrowed(mut query: CompiledEntityQuery, ids: Vec<Identifier>, start: &PageStart, extent: CandidateExtent) -> CompiledEntityQuery {
        query.selection.default_location = DefaultLocationNarrowing::Candidates(OrderedCandidates::new(ids, start, extent));
        query
    }

    /// The Sensors within the square, two of them named by the index for the
    /// first page.
    fn two_named(extent: CandidateExtent) -> CompiledEntityQuery {
        narrowed(sensors_within_square(), sensors([1, 2]), &first_page().start, extent)
    }

    /// The page of 100 continued past `s001`, read ascending.
    fn past_s001() -> PageWindow {
        PageWindow::after(100, sensors([1]).remove(0))
    }

    /// The page of 100 continued back before `s009`, read descending.
    fn before_s009() -> PageWindow {
        PageWindow {
            limit: 100,
            start: PageStart::Cursor(Some(PageCursor::Before(sensors([9]).remove(0)))),
        }
    }

    /// The pages continued past a cursor either way, each beside every
    /// candidate an index names from its cursor in the order it is read.
    fn continued_pages() -> [(&'static str, PageWindow, Vec<Identifier>); 2] {
        [("after", past_s001(), sensors([2, 3])), ("before", before_s009(), sensors([8, 7]))]
    }

    /// The statements that count the total of a counted page continued past
    /// a cursor, which its rows never carry: the count, and the count walked
    /// after a short walk when the page has one.
    fn counted_apart(total: EntityTotal) -> (SelectStatement, Option<SelectStatement>) {
        let EntityTotal::Counted(total) = total else {
            panic!("past a cursor the total is a count of its own");
        };
        (total.count, total.walked.map(|walked| walked.select))
    }

    /// The candidates are bound as one array beside the `datasetId` matches,
    /// sorted once, each looked up in `entities` by its identifier, tested
    /// for the Sensor type on its search row, probed for the relation behind
    /// a fence, and cut to the window.
    #[test]
    fn an_indexed_geo_page_walks_the_named_ids_in_order_and_probes_each() {
        assert_statement_snapshot!(
            "indexed-geo-page-an-indexed-geo-page-walks-the-named-ids-in-order-and-probes-each",
            built(&two_named(CandidateExtent::Complete), &first_page(), CountPolicy::Omit).select
        );
    }

    /// A prefix holds every candidate up to its last, so the `datasetId`
    /// matches are read up to it, and the page reaches through that candidate
    /// alone, whatever the rows it reads.
    #[test]
    fn a_prefix_reads_the_dataset_matches_up_to_its_last_identifier() {
        let page = built(&two_named(CandidateExtent::Prefix), &first_page(), CountPolicy::Omit);
        assert_eq!((page.answer, page.read_through), (PageAnswer::Final, ReadThrough::LastCandidate));
        assert_statement_snapshot!("indexed-geo-page-a-prefix-reads-the-dataset-matches-up-to-its-last-identifier", page.select);
    }

    #[test]
    fn complete_candidates_read_every_dataset_match() {
        let page = built(&two_named(CandidateExtent::Complete), &first_page(), CountPolicy::Omit);
        assert_eq!((page.answer, page.read_through), (PageAnswer::Final, ReadThrough::EveryMatch));
        let sql = page.select.to_string(PostgresQueryBuilder);
        assert!(sql.contains(r#""geo_dataset_entity"."id""#), "{sql}");
        assert!(!sql.contains(r#""geo_dataset_entity"."id" <="#), "{sql}");
    }

    /// Clause 5.5.9.1: a forward page continues past its cursor and a
    /// backward one before it, read descending, and the `datasetId` matches
    /// lie past the cursor and up to the prefix's last candidate either way.
    #[test]
    fn a_cursor_page_starts_its_dataset_matches_past_the_cursor() {
        let after = past_s001();
        let forward = narrowed(sensors_within_square(), sensors([2, 3]), &after.start, CandidateExtent::Prefix);
        assert_statement_snapshot!(
            "indexed-geo-page-a-cursor-page-starts-its-dataset-matches-past-the-cursor-1",
            built(&forward, &after, CountPolicy::Omit).select
        );
        let before = before_s009();
        let backward = narrowed(sensors_within_square(), sensors([8, 7]), &before.start, CandidateExtent::Prefix);
        let page = built(&backward, &before, CountPolicy::Omit);
        assert_eq!(page.read_order, ReadOrder::Descending);
        assert_statement_snapshot!("indexed-geo-page-a-cursor-page-starts-its-dataset-matches-past-the-cursor-2", page.select);
    }

    /// No index answers `!=`, so `q` is probed beside the relation, and
    /// `attrs` is tested on the search row of each named Entity.
    #[test]
    fn an_unkeyed_q_and_attrs_are_tested_on_each_named_entity() {
        let mut query = filtered(two_named(CandidateExtent::Complete), "\"https://example.com/status\"!=\"fail\"");
        query.selection.attrs = vec![iri("temperature")];
        assert_statement_snapshot!(
            "indexed-geo-page-an-unkeyed-q-and-attrs-are-tested-on-each-named-entity",
            built(&query, &first_page(), CountPolicy::Omit).select
        );
    }

    /// The page takes one access path whatever is bound, so it runs on the
    /// sessions opened with the generic plan and without parallel workers in
    /// force, and every test of the reference reads it from a scalar
    /// subquery, evaluated once per execution under a generic plan.
    #[test]
    fn an_indexed_geo_page_is_planned_once_per_connection() {
        let page = built(&two_named(CandidateExtent::Prefix), &first_page(), CountPolicy::Omit);
        assert_eq!(page.planning, StatementPlanning::GenericGatedBranches);
        let sql = page.select.to_string(PostgresQueryBuilder);
        let read = sql.matches("ST_MakeValid(ST_GeomFromEWKB(").count();
        assert!(read > 0, "{sql}");
        assert_eq!(sql.matches("(SELECT ST_MakeValid(ST_GeomFromEWKB(").count(), read, "{sql}");
    }

    /// A keyed page and a counted page look the candidates up beside the
    /// hoisted arm only when they are every one and at most 64; a prefix, or
    /// 65, leaves them reading their spatial index as with no narrowing.
    #[test]
    fn a_keyed_or_counted_page_reads_complete_small_candidates_alone() {
        let pages: [(CompiledEntityQuery, CountPolicy); 2] = [
            (filtered(sensors_within_square(), FAILING), CountPolicy::Omit),
            (sensors_within_square(), CountPolicy::Emit),
        ];
        let start = first_page().start;
        for (query, count) in pages {
            let unnarrowed = built(&query, &first_page(), count).select.to_string(PostgresQueryBuilder);
            let read = |ids: Vec<Identifier>, extent: CandidateExtent| {
                built(&narrowed(query.clone(), ids, &start, extent), &first_page(), count)
                    .select
                    .to_string(PostgresQueryBuilder)
            };
            assert_eq!(read(sensors(0..3), CandidateExtent::Prefix), unnarrowed, "{count:?}");
            assert_eq!(read(sensors(0..65), CandidateExtent::Complete), unnarrowed, "{count:?}");
            let looked_up = read(sensors(0..64), CandidateExtent::Complete);
            assert_ne!(looked_up, unnarrowed, "{count:?}");
            assert!(looked_up.contains(r#""geo_candidate"."id" = ANY("#), "{looked_up}");
        }
        let counted = built(
            &narrowed(sensors_within_square(), sensors(0..2), &start, CandidateExtent::Complete),
            &first_page(),
            CountPolicy::Emit,
        );
        assert_statement_snapshot!("indexed-geo-page-a-keyed-or-counted-page-reads-complete-small-candidates-alone", counted.select);
    }

    /// Clause 6.3.13: the total counts every match, and the candidates of a
    /// page continued past a cursor name none before it, so the count reads
    /// the spatial index as with no narrowing while the page itself still
    /// walks the candidates, forward and backward alike.
    #[test]
    fn a_continued_cursor_page_counts_its_total_as_with_no_candidates() {
        for (direction, window, ids) in continued_pages() {
            let unnarrowed = counted_apart(built(&sensors_within_square(), &window, CountPolicy::Emit).total);
            let page = built(
                &narrowed(sensors_within_square(), ids, &window.start, CandidateExtent::Complete),
                &window,
                CountPolicy::Emit,
            );
            let sql = page.select.to_string(PostgresQueryBuilder);
            assert!(sql.contains(r#""index_named""#), "{direction}: {sql}");
            let counted = counted_apart(page.total);
            assert_eq!(counted, unnarrowed, "{direction}");
            assert_statement_snapshot!(
                format!("indexed-geo-page-a-continued-cursor-page-counts-its-total-as-with-no-candidates-{direction}"),
                counted.0
            );
        }
    }

    /// The keyed page beside a geo-query reads the geo-query's box hits ahead
    /// of its terms, and its count and the count walked after its short walk
    /// test the whole filter; past a cursor each reads the spatial index as
    /// with no narrowing, so every match is counted whichever way the page
    /// continues.
    #[test]
    fn a_continued_keyed_cursor_page_reads_and_counts_as_with_no_candidates() {
        let keyed = filtered(sensors_within_square(), FAILING);
        for (direction, window, ids) in continued_pages() {
            let unnarrowed = built(&keyed, &window, CountPolicy::Emit);
            let page = built(
                &narrowed(keyed.clone(), ids, &window.start, CandidateExtent::Complete),
                &window,
                CountPolicy::Emit,
            );
            assert_eq!(page.select, unnarrowed.select, "{direction}");
            let counted = counted_apart(page.total);
            assert!(counted.1.is_some(), "{direction}: a keyed page counts by walking after its short walk");
            assert_eq!(counted, counted_apart(unnarrowed.total), "{direction}");
            assert_statement_snapshot!(
                format!("indexed-geo-page-a-continued-keyed-cursor-page-reads-and-counts-as-with-no-candidates-{direction}"),
                counted.0
            );
        }
    }
}
