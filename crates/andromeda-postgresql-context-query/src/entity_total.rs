//! The total a counted entity query reports (clause 6.3.13): how the store
//! reads it, and the statement that counts it when the page cannot carry it.

use crate::{
    census_total::{census_counted_type, census_total},
    count_walk::{CountWalk, CountWalks},
    entity_conditions::{GeoFilter, QFilter, build_entity_conditions},
    entity_page::GatedStep,
    entity_relations::{EntityRelations, RowSource},
    keyed_count::{CountedRead, count_bound, keyed_count},
    keyed_page::page_bound as keyed_page_bound,
};
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, entity::compiled::CompiledEntityQuery, standing_instant::StandingInstant};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::ReferenceReading,
    id_pattern_trigrams::ID_PATTERN_CANDIDATE_BOUND,
    one_time_gate::CandidateBound,
    q_predicate::keyed_term::{CandidateRead, KeyedCandidates},
    query_names::QueryNames,
};
use sea_query::{Asterisk, Condition, DynIden, Expr, Func, Query, SelectStatement};

/// How the store reads the total a counted entity query reports (clause
/// 6.3.13).
pub enum EntityTotal {
    /// The query asked for no total.
    Omitted,
    /// The rows of an offset page carry the total, so the common case runs
    /// in one round-trip: every row of a plain page, the rows of a gated page
    /// when its index branch answered. An empty page, or a gated page another
    /// branch answered, carries none, and only then is the count run.
    OnPageRows {
        /// The count run when the page carries no total.
        uncounted: TotalCount,
    },
    /// The page is a keyset window (clause 5.5.9.1), whose predicate keeps only
    /// the entities past its cursor, so a window count over it would count
    /// those alone, or a value walk page, whose branches each read part of the
    /// selection. The total is always this separate count over the whole
    /// selection.
    Counted(TotalCount),
}

/// The statements that count a total its page does not carry.
pub struct TotalCount {
    /// The count over the whole selection. It answers no total (NULL) when
    /// it walks the selection and the guard it walks behind finds a JSON
    /// literal among the guarded Attributes, and `literal` then counts.
    pub count: SelectStatement,
    /// The count run instead after some steps of a keyed page, `None` for a
    /// page whose rows name no gated step.
    pub walked: Option<WalkedCount>,
    /// The statements counting in place of a count whose guard finds a JSON
    /// literal and which so answers no total; `None` when no count is
    /// guarded. Boxed, as only a count past a tripped guard reads them.
    pub literal: Option<Box<LiteralCounts>>,
}

/// The count a page runs for its total, and the statements counting in its
/// place when it answers none.
pub struct ChosenCount {
    /// The count the page's gated step chose.
    pub count: SelectStatement,
    /// The statements counting when `count` answers no total; `None` when
    /// `count` always answers one. Boxed, as only a count past a tripped
    /// guard reads them.
    pub literal: Option<Box<LiteralCounts>>,
}

/// The statements counting a total after the guard of a count found a JSON
/// literal among the Attributes it reads without one.
///
/// The store reads `holders`, then walks the selection keeping the literal
/// readings of those Attributes alone, behind the guard of the rest
/// ([`build_narrowed_count`](crate::entity::build_narrowed_count)), and runs
/// `every_literal` when no Attribute is left to guard or that walk's guard
/// finds a JSON literal too.
pub struct LiteralCounts {
    /// The guarded Attributes holding a JSON literal, one row with its key
    /// each. It binds no value, so any plan serves it.
    pub holders: SelectStatement,
    /// `SELECT COUNT(*)` over the selection under the whole filter reading
    /// every JSON literal, which always answers.
    pub every_literal: SelectStatement,
}

/// The selection walked and counted without reading candidates, behind the
/// guard of the JSON literals its `q` compares, and the steps of the page
/// after which it is the count run.
///
/// A short walk that fills the page found the matches dense where the
/// selection starts. A keyed page's short walk of 1 000 fills a page of a
/// hundred for a term about a tenth of the selection holds, which among
/// 500 000 Entities passes the count's candidate bound, so reading the
/// candidates first would only find too many of them. In a smaller selection, or behind the 5 000 identifiers
/// of an `idPattern` page, the term can stay within the bound, and the walk
/// then costs what the candidates would save. A pattern 5 000 of 1 000 000
/// identifiers match counts in 86 ms walked against 21 ms from its
/// candidates, and a value pattern a fifth of 10 000 Entities match in 11 ms
/// against 3 ms. A term whose few matches cluster at the start is walked too,
/// at the cost the walk has without the candidates. A page cut by its full
/// walk found more candidates than its bound, which passes the count's own
/// bound whenever that is no larger. A page its continued walk filled found
/// the matches a few in a hundred, and its term can stay within the count's
/// bound. Among 80 000 Vehicles `speed>107;status=="moving"` keeps 3.6%, and
/// its 8 672 `speed` candidates count without walking the selection.
pub struct WalkedCount {
    /// `SELECT COUNT(*)` over the selection under the whole filter, behind
    /// the guard of the JSON literals its `q` compares: it answers no total
    /// (NULL) when the guard finds a JSON literal among the guarded
    /// Attributes, and the literal counts of its [`TotalCount`] then count.
    pub select: SelectStatement,
    /// The steps whose page this count is run for.
    pub after: &'static [GatedStep],
}

impl TotalCount {
    /// The count to run for a page the gated `step` answered, `None` when
    /// its rows name none, beside the statements counting in its place when
    /// it answers no total.
    #[must_use]
    pub fn for_step(self, step: Option<GatedStep>) -> ChosenCount {
        let count = match (step, self.walked) {
            (Some(step), Some(walked)) if walked.after.contains(&step) => walked.select,
            (Some(GatedStep::ShortWalk | GatedStep::Candidates | GatedStep::FullWalk | GatedStep::ContinuedWalk) | None, _) => self.count,
        };
        ChosenCount { count, literal: self.literal }
    }
}

/// The candidates a total reads its matches from, in place of walking the
/// selection.
pub(crate) enum TotalCandidates<'q> {
    /// The terms of `q` an index answers, in the order the page reads them,
    /// and their candidates.
    Terms(Vec<KeyedCandidates<'q>>),
    /// The trigram matches of an `idPattern`, the selection's one filter,
    /// each rechecked against the pattern as it is read.
    IdPattern(Box<SelectStatement>),
}

/// The query a total counts the matches of, and how its fragments reach the
/// rows.
pub(crate) struct TotalSource<'a> {
    /// The query.
    pub(crate) query: &'a CompiledEntityQuery,
    /// The dictionary keys the query reads.
    pub(crate) names: &'a QueryNames,
    /// How the statement's fragments reach the rows.
    pub(crate) rows: &'a EntityRowRefs,
    /// The branch schema, `None` for the live branch.
    pub(crate) schema: Option<&'a DynIden>,
    /// The relation the page is driven by, which decides what of the
    /// selectors the whole filter is left to test.
    pub(crate) filtered: &'a RowSource,
    /// How the statement counting the total reads the geo-query's reference,
    /// which its planning decides.
    pub(crate) reading: ReferenceReading,
}

/// The total `count` asks for, carried on the page's rows when
/// `counted_on_page` says the page can, counted over the query's whole
/// filter, or from `candidates`, which the count reads in place of probing
/// every Entity for what they answer, the selection walked instead when the
/// page's short walk answered. The whole filter is `whole` when the page
/// compiled it, and is compiled here otherwise, only for a total that is
/// counted. A count that walks reads its `q` behind the guard of the JSON
/// literals it compares ([`CountWalks`]), and [`LiteralCounts`] count in its
/// place when the guard finds one.
///
/// # Errors
///
/// Fails as rendering the query's filter fails: a reference geometry with no
/// EWKB spelling, or a query-language rule a renderer decides first.
pub(crate) fn entity_total(
    source: &TotalSource<'_>,
    count: CountPolicy,
    counted_on_page: CountPolicy,
    whole: Option<Condition>,
    candidates: Option<TotalCandidates<'_>>,
) -> Result<EntityTotal, RenderError> {
    match count {
        CountPolicy::Omit => return Ok(EntityTotal::Omitted),
        CountPolicy::Emit => {}
    }
    let whole = match whole {
        Some(whole) => whole,
        None => build_entity_conditions(
            source.query,
            source.names,
            source.rows,
            source.filtered,
            QFilter::Whole,
            GeoFilter::Matched,
            source.reading,
        )?,
    };
    let relations = EntityRelations::for_count(source.query, &source.names.types, source.schema);
    let CountWalks { walk, literal } = CountWalks::of(source, &relations, whole)?;
    let total = match candidates {
        None => TotalCount {
            count: selection_count(source, walk),
            walked: None,
            literal,
        },
        Some(candidates) => {
            let (reads, after) = match candidates {
                TotalCandidates::Terms(terms) => {
                    let after = walked_after(terms.iter().map(|keyed| keyed.read), keyed_page_bound);
                    let reads = terms
                        .into_iter()
                        .map(|KeyedCandidates { term, select, read, .. }| {
                            Ok(CountedRead {
                                remainder: build_entity_conditions(
                                    source.query,
                                    source.names,
                                    source.rows,
                                    &relations.source,
                                    QFilter::Except(term),
                                    GeoFilter::Probed,
                                    source.reading,
                                )?,
                                candidates: select,
                                read,
                            })
                        })
                        .collect::<Result<Vec<CountedRead>, RenderError>>()?;
                    (reads, after)
                }
                TotalCandidates::IdPattern(select) => {
                    let read = CountedRead {
                        remainder: Condition::all(),
                        candidates: *select,
                        read: CandidateRead::Rechecked,
                    };
                    let after = walked_after([read.read], |_| CandidateBound::AtMost(ID_PATTERN_CANDIDATE_BOUND));
                    (vec![read], after)
                }
            };
            // clone: the walked count runs alone the walk the keyed count ends on
            let walked = walk.clone().statement();
            TotalCount {
                count: keyed_count(&relations, source.schema, source.rows, reads, walk),
                walked: Some(WalkedCount { select: walked, after }),
                literal,
            }
        }
    };
    Ok(match counted_on_page {
        CountPolicy::Emit => EntityTotal::OnPageRows { uncounted: total },
        CountPolicy::Omit => EntityTotal::Counted(total),
    })
}

/// The steps of a gated page after which its total is counted by walking,
/// for a page that read `reads` in turn, each under `page_bound`.
///
/// A page cut by its full walk found more candidates than every read's page
/// bound, which passes every count bound no larger, so the count would only
/// read them all to walk; a read whose count bound is larger may still
/// answer the count.
fn walked_after(reads: impl IntoIterator<Item = CandidateRead>, page_bound: impl Fn(CandidateRead) -> CandidateBound) -> &'static [GatedStep] {
    if reads.into_iter().all(|read| count_bound(read).reads_no_more_than(page_bound(read))) {
        &[GatedStep::ShortWalk, GatedStep::FullWalk]
    } else {
        &[GatedStep::ShortWalk]
    }
}

/// The statement counting every match of `source`'s query with no candidates
/// to read: the census count of a selection by one type alone
/// ([`census_total`]), `walk` as a statement of its own otherwise.
pub(crate) fn selection_count(source: &TotalSource<'_>, walk: CountWalk) -> SelectStatement {
    match census_counted_type(source.query, source.names) {
        Some(entity_type) => census_total(entity_type, source.schema, source.rows.standing()),
        None => walk.statement(),
    }
}

/// `SELECT COUNT(*)` over `relations` in the branch `schema` (`None` for the
/// live branch), the driving Entity standing at `standing`, filtered by
/// `condition`.
///
/// A type walk of several alternatives is counted over the union of its
/// disjoint streams, each read in the order of its range: counted as their
/// merge, the members would be sorted whole first.
pub(crate) fn count_over(relations: EntityRelations, schema: Option<&DynIden>, standing: StandingInstant, condition: Condition) -> SelectStatement {
    let mut count = Query::select();
    count.expr(Func::count(Expr::col(Asterisk)));
    relations.apply_from(&mut count, schema, standing);
    count.cond_where(condition);
    count.take()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity::{build_narrowed_count, build_query},
        entity_page::GatedStep,
        entity_total::{EntityTotal, LiteralCounts, TotalCount, WalkedCount, walked_after},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        page_window::PageWindow,
    };
    use andromeda_postgresql_query::{
        id_pattern_trigrams::ID_PATTERN_CANDIDATE_BOUND,
        one_time_gate::CandidateBound,
        ordering::ordering_reach::OrderingReach,
        q_predicate::keyed_term::CandidateRead,
        query_names::QueryNames,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, PostgresQueryBuilder, Query, SelectStatement};

    fn from(table: &str) -> SelectStatement {
        Query::select().column(Alias::new("x")).from(Alias::new(table)).take()
    }

    fn literal() -> Box<LiteralCounts> {
        Box::new(LiteralCounts {
            holders: from("holders"),
            every_literal: from("literal"),
        })
    }

    fn gated(after: &'static [GatedStep]) -> TotalCount {
        TotalCount {
            count: from("counted"),
            walked: Some(WalkedCount { select: from("walked"), after }),
            literal: Some(literal()),
        }
    }

    #[test]
    fn a_page_its_short_walk_answered_is_counted_by_walking() {
        assert_statement_snapshot!(
            "entity-total-a-page-its-short-walk-answered-is-counted-by-walking",
            gated(&[GatedStep::ShortWalk]).for_step(Some(GatedStep::ShortWalk)).count
        );
    }

    /// Whichever count a step chooses, a guard of it that finds a JSON
    /// literal answers no total, and the literal counts count in its place.
    #[test]
    fn the_literal_counts_are_returned_beside_each_chosen_count() {
        let rendered = |literal: Option<Box<LiteralCounts>>| {
            literal.map(|literal| {
                (
                    literal.holders.to_string(PostgresQueryBuilder),
                    literal.every_literal.to_string(PostgresQueryBuilder),
                )
            })
        };
        for step in [
            Some(GatedStep::ShortWalk),
            Some(GatedStep::Candidates),
            Some(GatedStep::FullWalk),
            Some(GatedStep::ContinuedWalk),
            None,
        ] {
            assert_eq!(
                rendered(gated(&[GatedStep::ShortWalk]).for_step(step).literal),
                rendered(Some(literal())),
                "{step:?}"
            );
        }
    }

    #[test]
    fn a_page_another_step_answered_or_an_empty_page_reads_the_candidates() {
        for (index, step) in [Some(GatedStep::Candidates), Some(GatedStep::FullWalk), None, Some(GatedStep::ContinuedWalk)]
            .into_iter()
            .enumerate()
        {
            assert_statement_snapshot!(
                format!("entity-total-a-page-another-step-answered-or-an-empty-page-reads-the-candidates-{}", index + 1),
                gated(&[GatedStep::ShortWalk]).for_step(step).count
            );
        }
    }

    #[test]
    fn a_page_its_full_walk_answered_is_walked_when_the_walk_follows_it() {
        let after = &[GatedStep::ShortWalk, GatedStep::FullWalk];
        assert_statement_snapshot!(
            "entity-total-a-page-its-full-walk-answered-is-walked-when-the-walk-follows-it-1",
            gated(after).for_step(Some(GatedStep::FullWalk)).count
        );
        assert_statement_snapshot!(
            "entity-total-a-page-its-full-walk-answered-is-walked-when-the-walk-follows-it-2",
            gated(after).for_step(Some(GatedStep::Candidates)).count
        );
    }

    fn query(q: &str) -> CompiledEntityQuery {
        let mut query = CompiledEntityQuery::builder().selection(EntitySelection::builder().build()).build();
        query.selection.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded(q.parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        query
    }

    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [("speed", 7), ("temperature", 12), ("observedOn", 13), ("isParkedIn", 19), ("category", 20)]
                    .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            types: ResolvedNames::default(),
            ..QueryNames::default()
        }
    }

    /// How the total of the counted page of `q` over `window` is read.
    fn total_of(q: &str, window: &PageWindow) -> EntityTotal {
        build_query(&ContextTarget::Live, &query(q), window, CountPolicy::Emit, &names(), OrderingReach::Whole)
            .expect("valid entity query")
            .total
    }

    /// The statements counting the total of the counted page of `q` over
    /// `window`.
    fn counts_of(q: &str, window: &PageWindow) -> TotalCount {
        match total_of(q, window) {
            EntityTotal::OnPageRows { uncounted: count } | EntityTotal::Counted(count) => count,
            EntityTotal::Omitted => panic!("a counted query has a total"),
        }
    }

    fn after_of(q: &str, window: &PageWindow) -> &'static [GatedStep] {
        let EntityTotal::OnPageRows { uncounted } = total_of(q, window) else {
            panic!("a first keyed page carries its total when its candidates answer");
        };
        uncounted.walked.expect("a keyed page has a walked count").after
    }

    /// Every keyed read counts as many candidates as its page reads, so a page
    /// past every bound is counted by walking, and so is a page its short walk
    /// filled, a page of one among them. An identifier pattern's page reads
    /// 1,000 matches and its count 10,000, so a page past its bound may still
    /// be counted from them.
    #[test]
    fn a_full_walk_is_counted_by_walking_only_when_every_count_reads_no_more_candidates_than_its_page() {
        for (q, window) in [
            ("\"https://example.com/temperature\"~=\"text-71.*\"", PageWindow::offset(100, 0)),
            ("\"https://example.com/temperature\">2024-01-15T12:00:00Z", PageWindow::offset(100, 0)),
            (
                "\"https://example.com/temperature\"~=\"text-71.*\";\"https://example.com/observedOn\">2024-01-15T12:00:00Z",
                PageWindow::offset(100, 0),
            ),
            ("\"https://example.com/temperature\">3", PageWindow::offset(1, 0)),
        ] {
            assert_eq!(after_of(q, &window), &[GatedStep::ShortWalk, GatedStep::FullWalk], "{q}");
        }
        assert_eq!(
            walked_after([CandidateRead::Rechecked], |_| CandidateBound::AtMost(ID_PATTERN_CANDIDATE_BOUND)),
            &[GatedStep::ShortWalk]
        );
    }

    /// A top-level disjunction yields no keyed conjunct, so an empty page's
    /// count walks the selection, behind the guard of both arms' Attribute.
    #[test]
    fn a_top_level_disjunction_counts_by_the_guarded_walk_of_the_selection() {
        let total = counts_of(
            "\"https://example.com/temperature\">3|\"https://example.com/temperature\"<-100",
            &PageWindow::offset(0, 0),
        );
        assert!(total.walked.is_none());
        assert!(total.literal.is_some());
        assert_statement_snapshot!("entity-total-a-top-level-disjunction-counts-by-the-guarded-walk-of-the-selection", total.count);
    }

    #[test]
    fn the_literal_walk_counts_the_whole_filter_with_every_literal_reading() {
        let total = counts_of("\"https://example.com/temperature\"~=\"text-71.*\"", &PageWindow::offset(100, 0));
        assert_statement_snapshot!(
            "entity-total-the-literal-walk-counts-the-whole-filter-with-every-literal-reading",
            total.literal.expect("a guarded count has literal counts").every_literal
        );
    }

    /// The walk counting `q` after the read of its guarded Attributes found
    /// JSON literals in those keyed `holders`.
    fn narrowed_of(q: &str, holders: &[i32]) -> Option<SelectStatement> {
        let compiled = query(q);
        let planning = build_query(
            &ContextTarget::Live,
            &compiled,
            &PageWindow::offset(100, 0),
            CountPolicy::Emit,
            &names(),
            OrderingReach::Whole,
        )
        .expect("valid entity query")
        .total_planning;
        let holders: Vec<AttributeNameKey> = holders.iter().copied().map(AttributeNameKey::from).collect();
        build_narrowed_count(&ContextTarget::Live, &compiled, &names(), planning, &holders).expect("valid narrowed count")
    }

    /// The guard of a narrowed walk and the walk behind it, values inlined.
    fn guard_and_walk(statement: &SelectStatement) -> (String, String) {
        let sql = statement.to_string(PostgresQueryBuilder);
        let (guard, walk) = sql.split_once("THEN NULL::bigint").expect("a guarded walk");
        (guard.to_owned(), walk.to_owned())
    }

    /// Every literal reading, and every probe of the guard, first tests that
    /// the instance is a Property holding an object, once each.
    fn literal_readings(sql: &str) -> usize {
        sql.matches(r#""ca"."attribute_kind" = (1) AND "ca"."value_object" IS NOT NULL"#).count()
    }

    /// `temperature` (12) holds a JSON literal and `speed` (7) none, so the
    /// walk keeps `temperature`'s literal reading and probes `speed` alone.
    #[test]
    fn the_narrowed_walk_keeps_the_literal_readings_of_its_holders_behind_the_guard_of_the_rest() {
        let q = "\"https://example.com/speed\">100;\"https://example.com/temperature\">100";
        let narrowed = narrowed_of(q, &[12]).expect("speed is left to guard");
        let (guard, walk) = guard_and_walk(&narrowed);
        assert!(guard.contains(r#""ca"."attribute_name_key" = (7)"#), "{guard}");
        assert!(!guard.contains("(12)"), "{guard}");
        assert_eq!(literal_readings(&guard), 1, "{guard}");
        assert_eq!(literal_readings(&walk), 1, "{walk}");
        let every_literal = counts_of(q, &PageWindow::offset(100, 0))
            .literal
            .expect("a guarded count has literal counts")
            .every_literal
            .to_string(PostgresQueryBuilder);
        assert_eq!(literal_readings(&every_literal), 2, "{every_literal}");
        assert_statement_snapshot!(
            "entity-total-the-narrowed-walk-keeps-the-literal-readings-of-its-holders-behind-the-guard-of-the-rest",
            narrowed
        );
    }

    #[test]
    fn no_narrowed_walk_is_left_when_every_guarded_attribute_holds_a_literal() {
        assert!(narrowed_of("\"https://example.com/speed\">100;\"https://example.com/temperature\">100", &[7, 12]).is_none());
    }

    /// No Attribute holds a JSON literal once the one that tripped the guard
    /// is gone, so the walk is the one the first count ended on.
    #[test]
    fn a_narrowed_walk_without_holders_is_the_walk_the_first_count_ended_on() {
        let q = "\"https://example.com/speed\">100;\"https://example.com/temperature\">100";
        let walked = counts_of(q, &PageWindow::offset(100, 0))
            .walked
            .expect("a keyed page has a walked count")
            .select;
        assert_eq!(
            narrowed_of(q, &[]).expect("both are left to guard").to_string(PostgresQueryBuilder),
            walked.to_string(PostgresQueryBuilder)
        );
    }

    /// A Linked Entity hop's landing Attribute is guarded like an own one, so
    /// holding a literal it keeps its reading while `speed` is probed.
    #[test]
    fn a_hop_landing_on_a_holder_keeps_its_literal_reading_while_the_rest_is_guarded() {
        let narrowed = narrowed_of(
            "\"https://example.com/isParkedIn\"{\"https://example.com/category\"}==\"commercial\";\"https://example.com/speed\">1",
            &[20],
        )
        .expect("speed is left to guard");
        let (guard, walk) = guard_and_walk(&narrowed);
        assert!(guard.contains(r#""ca"."attribute_name_key" = (7)"#), "{guard}");
        assert!(!guard.contains("(20)"), "{guard}");
        assert_eq!(literal_readings(&guard), 1, "{guard}");
        assert_eq!(literal_readings(&walk), 1, "{walk}");
        assert_statement_snapshot!(
            "entity-total-a-hop-landing-on-a-holder-keeps-its-literal-reading-while-the-rest-is-guarded",
            narrowed
        );
    }

    #[test]
    fn a_count_without_a_walk_runs_whatever_the_step() {
        let count = TotalCount {
            count: from("counted"),
            walked: None,
            literal: None,
        };
        let chosen = count.for_step(Some(GatedStep::ShortWalk));
        assert!(chosen.literal.is_none());
        assert_statement_snapshot!("entity-total-a-count-without-a-walk-runs-whatever-the-step", chosen.count);
    }

    #[test]
    fn each_step_is_read_back_from_the_value_its_branch_names_itself_by() {
        for (value, step) in [
            (1, GatedStep::ShortWalk),
            (2, GatedStep::Candidates),
            (3, GatedStep::FullWalk),
            (4, GatedStep::ContinuedWalk),
        ] {
            assert_eq!(GatedStep::try_from(value).ok(), Some(step));
        }
        assert!(GatedStep::try_from(0_i16).is_err());
    }
}
