//! The walks of a gated page: the Entities of the selection visited in the
//! walk's order, each it yields tested and probed on its own.
//!
//! The short walk visits the first Entities of the selection, the continued
//! walk the next ones when the short walk's matches project the page full
//! within them, and the full walk every Entity, or every candidate of a read
//! whose candidates hold every match of the probe and more. The continued
//! walk skips what the short walk visited through the `OFFSET` of its
//! selection, which reads the skipped Entities without probing them, and
//! hands on the short walk's matches with its own. The walk of the
//! identifiers an index named visits them in page order, each looked up by
//! its identifier and probed and tested as the full walk's Entities are
//! ([`named_walk`]).
//!
//! The short and the continued walk visit the selection in the walk's order
//! ([`WalkOrder`]), and the full walk in page order. Page order is the order
//! the page is cut in, which under an `orderBy` on an Attribute is the clause
//! 4.23.2 sort key: no index yields it, so a bounded walk in page order reads
//! and sorts every member of the selection before its first probe. A keyed
//! page of `status=="fail"` among 500 000 Sensors ordered by a number takes 776
//! to 879 ms that way, and the page of one stop's 1 078 times among 719 663
//! ordered by a String 1 152 to 1 312 ms. A walk in value order reads instead,
//! for each column a value index orders, the carriers of the Attribute in that
//! order, each probed and tested as a walk in page order probes its Entities
//! and capped at what the walk needs, and keeps their `UNION ALL`. Each
//! column's read opens only while its column holds every instance, so at most
//! one keeps anything, and a String or a mix of kinds leaves both walks empty.
//! An Entity without the Attribute ranks after every value (clause 4.23.2) and
//! no carrier read visits it, so the full walk, which must reach it, stays in
//! page order.
//!
//! The walk of several types is one stream per alternative, each in
//! identifier order and disjoint from the others, which PostgreSQL never
//! merges in order without sorting every member first. In page order the
//! short and the continued walk read each stream up to the end of their span
//! and visit the span of the merge, so a short walk of 1 000 Entities reads at
//! most 1 000 of each type. In value order they read the carriers among the
//! union of the streams, which the value index orders whatever stream a
//! carrier's Entity is in. The full walk walks each stream on its own up to
//! the matches the page needs, and merges what they keep.
//!
//! Every walk reads the selection as a subquery in its order and probes each
//! Entity it yields in a lateral subquery behind `OFFSET 0`, which the
//! planner can neither merge into the walk nor turn into a join. Probed as a
//! filter of the walk, a term the planner prices as rare becomes a hash of
//! every match against the whole selection, which reads every Entity however
//! soon the page fills: among 500 000 Entities a term 50 000 of them hold,
//! spread through the selection, cuts its page in 84 ms that way and in 3 ms
//! walked.
//!
//! The full walk, fenced by `OFFSET 0` alone, is planned to yield every row,
//! so whatever it reads beside the selection is planned as a join of every
//! Entity, sorted by identifier before the first probe. A walk therefore
//! reads its selection by the selectors alone and, when they or its sort keys
//! read the search row, looks it up for each Entity it yields in a lateral
//! subquery behind `OFFSET 0` keyed on the Entity's `entity_key`. Joined
//! plainly, the search row makes a merge join of
//! every Entity with every search row, 343 ms among 500 000 Entities with a
//! 22 MB external sort. A walk that fills its page from matches one Entity in
//! ten holds takes 2.0 ms looked up per Entity, against 290 ms joined plainly.
//!
//! Every other filter (`attrs`, the projected members, `scopeQ`) is tested on
//! each Entity the walk yields, through a search row it looks up for itself,
//! in one more such subquery outside the walk's `LIMIT`, so the short walk
//! visits its length
//! of the selection whatever the filters keep. As a filter of the walk, the
//! standing instance `attrs` reads becomes a semi-join over every carrier of
//! the Attribute, which sorts every Entity by identifier in 946 ms: a keyed
//! page beside `attrs` takes 757 to 817 ms that way and 45 ms tested per
//! Entity, as without `attrs`. Tested inside the `LIMIT`, a filter few
//! Entities pass makes the short walk read the whole selection before it
//! falls short. When no read answers, such a filter still makes the full walk
//! visit the whole selection, so a gated page also reads it from its own
//! index ([`filter_reads`](crate::filter_reads)).

use crate::{
    entity_conditions::{EntityConditions, all_of},
    entity_page::ProjectedPage,
    entity_relations::EntityRelations,
    gated_page::{PageSource, cut},
    value_order::varying_keys,
    walk_selection::{WalkOrder, WalkSpan, every_in_page_order, in_named_order, in_page_order, in_value_order, walk_start},
    walk_streams::merged,
    walked_column::WalkedColumn,
};
use andromeda_ngsi_ld_query::{page_window::PageWindow, read_order::ReadOrder};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    one_time_gate::{walk_matches::WalkMatches, wrapped},
    sort_key::KeyOrder,
};
use andromeda_postgresql_schema::current::EntitySearch;
use andromeda_postgresql_seaquery::literal::int_literal;
use sea_query::{Alias, Asterisk, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement, SimpleExpr, UnionType};

/// The name the short walk reads the Entities it probes under.
#[derive(Iden, Clone, Copy)]
#[iden = "walked"]
pub(crate) struct Walked;

/// The name of the probe a walk joins to each Entity it visits, one row when
/// the Entity passes and none otherwise.
#[derive(Iden, Clone, Copy)]
#[iden = "kept"]
struct Kept;

/// The name of the filters a walk tests each Entity it yields by, one row
/// when the Entity passes and none otherwise.
#[derive(Iden, Clone, Copy)]
#[iden = "filtered"]
struct Filtered;

/// The rows the short walk's probe reads: `entity_key` and `id` from the
/// walked Entity, in the branch of `rows` and standing at their instant.
pub(crate) fn walked_rows(rows: &EntityRowRefs) -> EntityRowRefs {
    EntityRowRefs::unaliased(rows.schema().cloned()).keyed_by(Walked).standing_at(rows.standing())
}

/// The walks of a gated page: the selection in the walk's order, each Entity
/// it yields probed for the filter.
pub(crate) struct PageWalk<'a> {
    /// What the walks read: the selection's relations, or fewer when the
    /// probe reads the rest.
    pub(crate) source: PageSource<'a>,
    /// The filters the walks keep every Entity they visit by: the selection
    /// they read, and the rest, over [`walked_rows`], tested on each Entity it
    /// yields, so the short walk visits `short` Entities of the selection at
    /// most.
    pub(crate) walked: EntityConditions,
    /// The filter each visited Entity is probed for, over [`walked_rows`].
    pub(crate) probe: Condition,
    /// How many Entities the short walk visits.
    pub(crate) short: u32,
    /// How many Entities past the short walk the continued walk visits, when
    /// the short walk's matches project the page full within them; `None`
    /// when the page never walks on.
    pub(crate) continued: Option<u32>,
    /// The order the short and the continued walk visit the selection in;
    /// the full walk visits it in page order whatever this says.
    pub(crate) order: WalkOrder,
}

/// The short walk: the first `walk.short` Entities of the selection in the
/// walk's order, from where `window` starts, that the filters and the probe
/// keep, at most `need` of them, and the order its rows come back in.
///
/// The filters and the probe test the Entities the walk yields rather than
/// the walk itself, so the walk visits `walk.short` Entities at most whatever
/// they keep. A walk shorter than `need` cannot fill the page, so it visits
/// none.
pub(crate) fn short_walk(walk: &PageWalk<'_>, window: &PageWindow, need: u64) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    bounded_walk(walk, window, WalkSpan::First(short_length(walk, need)), Vec::new(), need)
}

/// The continued walk over the short walk's matches ([`WalkMatches::Short`]),
/// which holds those matches and then the Entities among the next
/// `walk.continued` of the selection in the walk's order that the filters and
/// the probe keep, at most `need` together, ordered as `order` orders the
/// page. `None` when the page never walks on, its short walk visits no Entity,
/// or no number of the short walk's matches short of `need` projects the page
/// full.
///
/// The walk on runs only when the short walk fell short of `need` with
/// matches enough to project the page full within the continued walk
/// ([`projecting_matches`]), both read off the short walk's stored count in
/// one gate. It needs the matches the short walk lacks, which the `LIMIT` of
/// the whole stops it at when PostgreSQL merges the two walks in page order,
/// and never more than the gate leaves the short walk lacking.
pub(crate) fn continued_walk(walk: &PageWalk<'_>, window: &PageWindow, need: u64, order: &[(Alias, KeyOrder)]) -> Result<Option<SelectStatement>, RenderError> {
    let Some(continued) = walk.continued else {
        return Ok(None);
    };
    let short = short_length(walk, need);
    let Some(least) = projecting_matches(short, continued, need) else {
        return Ok(None);
    };
    let gates = vec![WalkMatches::Short.between(least, need)];
    let span = WalkSpan::Past {
        skipped: short,
        visited: continued,
    };
    let (on, _) = bounded_walk(walk, window, span, gates, need - least)?;
    let mut walks = WalkMatches::Short.rows();
    walks.union(UnionType::All, wrapped(on.select, "walked_on"));
    let mut matches = wrapped(walks.take(), "walks");
    for (column, key_order) in order {
        key_order.order_by(&mut matches, Expr::col(column.clone()));
    }
    matches.limit(need);
    Ok(Some(matches))
}

/// The fewest matches a short walk of `short` Entities keeps that project a
/// page needing `need` full within the `continued` Entities past it, `None`
/// when no number of them short of `need` does.
///
/// Matches found at the short walk's rate fill the page after `need * short /
/// matches` Entities, so the projection stays within both walks from `need *
/// short / (short + continued)` matches on, rounded up.
fn projecting_matches(short: u32, continued: u32, need: u64) -> Option<u64> {
    let visited = u64::from(short) + u64::from(continued);
    if short == 0 || visited == 0 {
        return None;
    }
    let least = (need * u64::from(short)).div_ceil(visited);
    (least < need).then_some(least)
}

/// How many Entities the short walk of `walk` visits for a page needing
/// `need`, none when it is shorter than `need`, since it cannot fill the page.
fn short_length(walk: &PageWalk<'_>, need: u64) -> u32 {
    if need > u64::from(walk.short) { 0 } else { walk.short }
}

/// The full walk: every Entity of the selection in page order, of those
/// `narrowing` keeps when it is given, that the filters and the probe keep,
/// cut to `window`, behind `gates`, each holding when an earlier step fell
/// short.
///
/// The full walk of the page narrows nothing. The index branch of a read
/// whose candidates hold every match of the probe and more narrows the
/// selection to them: it visits the candidates in page order, probing each,
/// and stops once the page is full, where cutting the page from them sorts
/// and judges every one.
///
/// A type walk of several alternatives is walked stream by stream, each
/// walk stopping at the matches the window reaches, and their matches merged
/// ([`merged`]): walked as one, the union of the streams would be sorted
/// whole before its first probe.
pub(crate) fn full_walk(
    walk: &PageWalk<'_>,
    window: &PageWindow,
    narrowing: Option<&SimpleExpr>,
    gates: &[SimpleExpr],
) -> Result<SelectStatement, RenderError> {
    let PageWalk { source, walked, probe, .. } = walk;
    let walk_stream = |relations: &EntityRelations| -> Result<ProjectedPage, RenderError> {
        let stream = PageSource { relations, ..*source };
        // clone: every stream is walked under the page's filters, narrowing and probe, each into a statement of its own
        let EntityConditions { selection, tested } = walked.clone();
        let selectors = all_of(selection).add_option(narrowing.cloned());
        let (every, _) = every_in_page_order(&stream, relations.walked(stream.query), selectors, walk_start(window))?;
        let ProjectedPage { select, order } = every;
        Ok(ProjectedPage {
            select: probed(stream.rows, select, &order, tested, probe.clone(), gates.to_vec()),
            order,
        })
    };
    let (first, rest) = source.relations.clone().streams();
    let rest = rest.iter().map(walk_stream).collect::<Result<Vec<ProjectedPage>, RenderError>>()?;
    Ok(merged(walk_stream(&first)?, rest, window, 0).select)
}

/// The walk of the identifiers `named` lists, sorted in page order: each
/// Entity of `source`'s selection among them, looked up by its identifier,
/// kept when `conditions` and `probe` hold over [`walked_rows`] as the full
/// walk keeps what it visits, cut to the source's window.
///
/// The selection is read through the walked relations
/// ([`EntityRelations::walked`]), so a search row the selectors read is looked
/// up for each Entity, and the walk stops once the window is cut.
///
/// # Errors
///
/// Fails as rendering the page's sort keys fails: a reference geometry with no
/// EWKB spelling, or a distance ordering with no reference geometry.
pub(crate) fn named_walk(
    source: &PageSource<'_>,
    conditions: EntityConditions,
    probe: Condition,
    named: SelectStatement,
) -> Result<ProjectedPage, RenderError> {
    let EntityConditions { selection, tested } = conditions;
    let relations = source.relations.walked(source.query);
    let (every, _) = in_named_order(source, relations, all_of(selection), named, walk_start(source.window))?;
    let ProjectedPage { select, order } = every;
    let mut matches = probed(source.rows, select, &order, tested, probe, Vec::new());
    cut(&mut matches, source.window, 0);
    Ok(ProjectedPage { select: matches, order })
}

/// The walk of `walk` over `span` from where `window` starts, in the walk's
/// order, each Entity it visits kept when the filters and the probe hold over
/// [`walked_rows`] and each of `gates` holds, at most `cap` of them, and the
/// order its rows come back in, its rows projected under the page's sort
/// columns.
///
/// The selection is read by its selectors alone, through the walked
/// relations ([`EntityRelations::walked`]), so a search row it reads is looked
/// up for each Entity it yields. In value order the walk is one walk per
/// column a value index orders, each capped at `cap` on its own and opened
/// only while its column holds every instance, so their `UNION ALL` holds at
/// most `cap` matches.
///
/// A column's walk orders its matches by the column's value and the
/// identifier alone ([`varying_keys`]). Within the read of one column's
/// carriers the rank and the other values are the same constant for every
/// row, so the read yields its rows in the order of those two keys, and the
/// walk takes them in the order they come and stops at the page's matches.
/// The statement reading the walk's matches orders them by every sort column,
/// as every other branch's rows are.
fn bounded_walk(walk: &PageWalk<'_>, window: &PageWindow, span: WalkSpan, gates: Vec<SimpleExpr>, cap: u64) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let source = &walk.source;
    let start = walk_start(window);
    let relations = source.relations.walked(source.query);
    // clone: the short and the continued walk each read the page's filters into a statement of their own
    let EntityConditions { selection, tested } = walk.walked.clone();
    let selectors = all_of(selection);
    match &walk.order {
        WalkOrder::Page => {
            let (visited, read_order) = in_page_order(source, relations, selectors, start, span)?;
            let ProjectedPage { select, order } = visited;
            let mut matches = probed(source.rows, select, &order, tested, walk.probe.clone(), gates);
            matches.limit(cap);
            Ok((ProjectedPage { select: matches, order }, read_order))
        }
        WalkOrder::Value(value) => {
            let read_order = start.read_order();
            let column_walk = |column: WalkedColumn, relations: EntityRelations, selectors: Condition, tested: Vec<Condition>, gates: Vec<SimpleExpr>| {
                let ProjectedPage { select, order } = in_value_order(source, value, column, relations, selectors, span);
                let mut matches = probed(source.rows, select, varying_keys(column, &order), tested, walk.probe.clone(), gates);
                matches.limit(cap);
                ProjectedPage { select: matches, order }
            };
            let [first, last] = WalkedColumn::ALL;
            // clone: each column's walk reads the selection under the same filters and gates, which the last column takes
            let first = column_walk(first, relations.clone(), selectors.clone(), tested.clone(), gates.clone());
            let last = column_walk(last, relations, selectors, tested, gates);
            let ProjectedPage { select: first, order } = first;
            let mut matches = wrapped(first, "column_walk");
            matches.union(UnionType::All, wrapped(last.select, "column_walk"));
            Ok((ProjectedPage { select: matches, order }, read_order))
        }
    }
}

/// Each Entity `selection` yields, kept when `tested` and `probe` hold over
/// the [`walked_rows`] of `rows` and each of `gates` holds, ordered by the
/// sort columns `ordered_by` names.
///
/// `selection` is read as a subquery behind its `LIMIT`, or behind `OFFSET 0`
/// without one, and the filters and the probe as lateral subqueries behind
/// `OFFSET 0`, which keeps the planner from merging any into another: it
/// visits the Entities in order, tests each in turn, and stops once the
/// statement has its rows.
fn probed<'k>(
    rows: &EntityRowRefs,
    selection: SelectStatement,
    ordered_by: impl IntoIterator<Item = &'k (Alias, KeyOrder)>,
    tested: Vec<Condition>,
    probe: Condition,
    gates: Vec<SimpleExpr>,
) -> SelectStatement {
    let mut matches = Query::select();
    matches.column((Walked, Asterisk)).from_subquery(selection, Walked);
    if !tested.is_empty() {
        matches.join_lateral(JoinType::InnerJoin, searched(&walked_rows(rows), all_of(tested)), Filtered, Condition::all());
    }
    matches.join_lateral(JoinType::InnerJoin, fenced(probe), Kept, Condition::all());
    for gate in gates {
        matches.and_where(gate);
    }
    for (column, key_order) in ordered_by {
        key_order.order_by(&mut matches, Expr::col((Walked, column.clone())));
    }
    matches.take()
}

/// `SELECT 1` when `condition` holds, behind `OFFSET 0`, which the planner can
/// neither merge into the statement it is joined to nor turn into a join.
fn fenced(condition: Condition) -> SelectStatement {
    let mut fence = Query::select();
    fence.expr(int_literal(1)).cond_where(condition).offset(0);
    fence.take()
}

/// `SELECT 1` from the search row of the Entity `walked` names, looked up by
/// its key, when `condition` holds over it, behind `OFFSET 0` as [`fenced`].
fn searched(walked: &EntityRowRefs, condition: Condition) -> SelectStatement {
    let mut fence = Query::select();
    fence
        .expr(int_literal(1))
        .from(walked.table(EntitySearch::Table))
        .cond_where(
            Condition::all()
                .add(walked.search_column(EntitySearch::EntityKey).eq(walked.entity_key_column()))
                .add(condition),
        )
        .offset(0);
    fence.take()
}

#[cfg(test)]
mod tests {
    use crate::page_walk::projecting_matches;
    use pretty_assertions::assert_eq;

    /// Matches at the short walk's rate fill the page within both walks from
    /// `need * 1 000 / 5 000` of them, rounded up, and 101 / 5 is 20.2.
    #[test]
    fn the_short_walk_projects_the_page_full_from_the_rounded_up_rate() {
        assert_eq!(projecting_matches(1000, 4000, 101), Some(21));
        assert_eq!(projecting_matches(1000, 4000, 21), Some(5));
    }

    /// A page needing one match is filled by the short walk's first, and a
    /// short walk visiting no Entity measures nothing.
    #[test]
    fn no_count_short_of_the_need_projects_a_page_of_one_or_a_walk_of_none() {
        assert_eq!(projecting_matches(1000, 4000, 1), None);
        assert_eq!(projecting_matches(1000, 4000, 0), None);
        assert_eq!(projecting_matches(0, 4000, 101), None);
    }
}
