//! A page whose selection an index narrows by a term the planner cannot
//! price, cut in the order that stops soonest.
//!
//! Left the choice, the planner either walks the selection in page order and
//! filters each Entity, or reads the term's index and sorts what it yields,
//! and it misjudges which costs less by orders of magnitude when the matches
//! cluster in page order or its estimate of the term is off. The statement
//! therefore tries each way in turn, and a gate on what the earlier ones found
//! switches each later one off:
//!
//! 1. the leading reads, one term after another, each counting the index
//!    entries that bound its candidates up to one past the short walk's
//!    length and, when they number at most that length, cutting the page from
//!    the selection narrowed to its candidates. A term so rare never pays a
//!    walk;
//! 2. on a page whose rows carry no total, in identifier order, the walk of
//!    the selection past one hash of the first keyed term's candidates, read
//!    up to their bound, when that term is read through a B-tree, a second
//!    keyed term follows it, its table changed little since its last vacuum
//!    and the verdict stored beside its
//!    count walks ([`GatedSteps::led`](crate::gated_steps::GatedSteps::led)).
//!    A conjunction of common terms then never probes the selection's first
//!    Entities for every term;
//! 3. a short walk of the first Entities of the selection in the walk's
//!    order, page order or the order of an ordered Attribute's value index,
//!    each probed for the filter. A term most Entities pass fills the page
//!    here;
//! 4. on a page that has one, a continued walk of the next Entities in the
//!    same order, when the short walk's matches project the page full within
//!    them;
//! 5. the trailing reads, one term after another, each reading its
//!    candidates up to one past a bound and, when they number at most the
//!    bound, cutting the page from the selection narrowed to them, or
//!    walking it in page order when the candidates hold Entities the walks'
//!    probe rejects, or, for a term's matches on a page whose rows carry no
//!    total, either of the two as a verdict stored beside their count chooses
//!    ([`IndexCut`](crate::gated_reads::IndexCut));
//! 6. the full walk of the selection in page order, each Entity probed for
//!    the filter, when every trailing read found more candidates than its
//!    bound.
//!
//! A page can also weigh its selection against its trailing reads
//! ([`WalkCover`]): when the census counts the selection's types at no more
//! than a budget, the trailing reads stay shut and the full walk follows the
//! walks directly.
//!
//! Each step is one branch of a `UNION ALL` behind a
//! [`one_time_gate`](andromeda_postgresql_query::one_time_gate). Every branch cuts the same window
//! over the same order, so whichever runs returns the page the plain
//! statement would. Each walk's matches and each trailing read's candidates
//! are stored once ([`WalkMatches`],
//! [`Candidates`](andromeda_postgresql_query::one_time_gate::candidates::Candidates)),
//! with their count beside them when a gate tests it, and every such gate
//! reads that one row, as every gate on a leading read reads the entry count
//! it stores ([`IndexEntries`]). The page takes its reads as [`GatedReads`],
//! each tried after the walks, before them, or both.
//!
//! The walks are a [`PageWalk`]'s. Walked in the order of the ordered
//! Attribute's value index, they read which value columns its instances
//! occupy, and the statement stores that row once, as a materialised CTE
//! ahead of every CTE, since PostgreSQL lets a CTE read only those before it.
//! An index branch narrows the selection to its candidates as an array
//! ([`narrowed_to`](andromeda_postgresql_query::one_time_gate::narrowed_to)),
//! looked up one by one. A branch that sorts them keeps the plain join of the
//! search row and the filters, since it looks each candidate up by its key. A
//! branch that walks them narrows the walk's selection the same way and
//! probes and tests each Entity as the full walk does.
//!
//! A counted page's index branch carries the total (clause 6.3.13) as
//! `COUNT(*) OVER ()`: it reads every candidate before it cuts the window,
//! so the count costs no second read of them, and it sorts its candidates
//! whatever they are. The walks carry no total, the short and continued
//! walks having seen part of the selection and the full walk stopping once
//! the page is cut. Each branch can also name itself on its rows
//! ([`GatedStep`]), so the count run when the page carries no total knows
//! what the page found.

use crate::{
    entity::window_and_sort_keys,
    entity_conditions::{EntityConditions, GeoFilter, QFilter, build_entity_conditions, selection_conditions, tested_conditions},
    entity_page::{GatedStep, PageTotal, ProjectedPage, StepColumn, projected_page},
    entity_relations::EntityRelations,
    gated_reads::{GatedReads, PageReads, TrailingRead, page_reads},
    gated_steps::{GatedSteps, Total, named},
    page_walk::{PageWalk, continued_walk, full_walk, short_walk, walked_rows},
    walk_cover::WalkCover,
    walk_selection::WalkOrder,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    page_window::{PageStart, PageWindow},
    read_order::ReadOrder,
};
use andromeda_postgresql_query::{
    entity_row_refs::EntityRowRefs,
    error::RenderError,
    geo_reference::ReferenceReading,
    one_time_gate::{CandidateBound, index_entries::IndexEntries, walk_matches::WalkMatches, wrapped},
    query_names::QueryNames,
};
use sea_query::{Condition, DynIden, ExprTrait, Query, SelectStatement, SimpleExpr, UnionType};

/// The statement a page is cut from: its relations, in the branch they are
/// read in, and the query and window it answers.
#[derive(Clone, Copy)]
pub(crate) struct PageSource<'a> {
    /// The relations the statement reads.
    pub(crate) relations: &'a EntityRelations,
    /// The branch schema, `None` for the live branch.
    pub(crate) schema: Option<&'a DynIden>,
    /// How the statement's fragments reach the rows.
    pub(crate) rows: &'a EntityRowRefs,
    /// The query.
    pub(crate) query: &'a CompiledEntityQuery,
    /// The window the page is.
    pub(crate) window: &'a PageWindow,
    /// The dictionary keys the query reads.
    pub(crate) names: &'a QueryNames,
    /// How the statement reads the geo-query's reference, which its planning
    /// decides.
    pub(crate) reading: ReferenceReading,
}

impl PageSource<'_> {
    /// The page cut from the selection filtered by `condition` over `window`,
    /// projected, with the order it is read in.
    ///
    /// A type walk of several alternatives is read as the union of its
    /// streams, which the page sorts whole: it is for a selection narrowed to
    /// few candidates, or one ordered by keys no stream is read in.
    pub(crate) fn page(&self, condition: Condition, window: &PageWindow) -> Result<(ProjectedPage, ReadOrder), RenderError> {
        self.page_through(self.relations.clone(), condition, window, PageTotal::Omitted)
    }

    /// The page cut from the selection read through `relations`, filtered by
    /// `condition` over `window`, projected and carrying `total`, with the
    /// order it is read in.
    pub(crate) fn page_through(
        &self,
        relations: EntityRelations,
        condition: Condition,
        window: &PageWindow,
        total: PageTotal,
    ) -> Result<(ProjectedPage, ReadOrder), RenderError> {
        self.page_beside(Query::select(), relations, condition, window, total)
    }

    /// The page [`PageSource::page_through`] cuts, its selection read beside
    /// the relations `page` already reads, which come first in its `FROM`
    /// list.
    pub(crate) fn page_beside(
        &self,
        mut page: SelectStatement,
        relations: EntityRelations,
        condition: Condition,
        window: &PageWindow,
        total: PageTotal,
    ) -> Result<(ProjectedPage, ReadOrder), RenderError> {
        relations.apply_from(&mut page, self.schema, self.rows.standing());
        page.cond_where(condition);
        let (keys, read_order) = window_and_sort_keys(&mut page, self.rows, self.query, window, &self.names.attributes, self.reading)?;
        Ok((projected_page(page, self.rows, keys, total), read_order))
    }

    /// The selection filtered as `q` and `geo` say, the geo-query's reference
    /// read as the statement reads it.
    pub(crate) fn condition(&self, q: QFilter<'_>, geo: GeoFilter<'_>) -> Result<Condition, RenderError> {
        build_entity_conditions(self.query, self.names, self.rows, &self.relations.source, q, geo, self.reading)
    }

    /// The filters of [`PageSource::condition`], split as a walk reads them:
    /// the selection over the statement's rows, and the rest over
    /// [`walked_rows`], each Entity the walk yields.
    pub(crate) fn conditions(&self, q: QFilter<'_>, geo: GeoFilter<'_>) -> Result<EntityConditions, RenderError> {
        Ok(EntityConditions {
            selection: selection_conditions(self.query, self.names, self.rows, &self.relations.source),
            tested: tested_conditions(self.query, self.names, &walked_rows(self.rows), q, geo, self.reading)?,
        })
    }
}

/// What a gated page's rows carry beside the Entity's key and sort keys.
#[derive(Clone, Copy)]
pub(crate) struct GatedColumns {
    /// Whether the index branches' rows carry the total, the walks' a null
    /// one.
    pub(crate) total: CountPolicy,
    /// Whether each branch names itself on its rows.
    pub(crate) step: StepColumn,
}

/// The projected page of `source` cut by the gated steps, which are each of
/// the leading `reads` in turn, the short walk of `walk` and its continued
/// walk, each of the trailing `reads` in turn up to the first taken whole,
/// and the full walk of `walk` when none is and every trailing read passed
/// its bound. Returns the order its rows come back in, its rows carrying what
/// `columns` asks for.
///
/// Under `cover` the trailing reads open only when the census exceeds its
/// budget, and the full walk also opens when it does not. A read taken whole
/// answers every page the walks leave, so it keeps no cover.
///
/// # Errors
///
/// Fails as rendering the plain page fails: a reference geometry with no EWKB
/// spelling, or a query-language rule a renderer decides first.
pub(crate) fn gated_page(
    source: &PageSource<'_>,
    walk: &PageWalk<'_>,
    reads: GatedReads,
    columns: GatedColumns,
    cover: Option<WalkCover>,
) -> Result<(ProjectedPage, ReadOrder), RenderError> {
    let need = source.window.need();
    let (short, read_order) = short_walk(walk, source.window, need)?;
    let ProjectedPage { select: short, order } = short;
    let continued = continued_walk(walk, source.window, need, &order)?;
    let short_length = u64::from(walk.short);
    let PageReads { leading, trailing } = page_reads(reads, short_length);
    let taken_whole = trailing.last().is_some_and(|trailing| trailing.read.bound == CandidateBound::Whole);
    let mut steps = GatedSteps::new(source, columns);
    match &walk.order {
        WalkOrder::Page => {}
        WalkOrder::Value(value) => {
            steps.ctes.cte(value.occupied(source.rows));
        }
    }
    let leading = leading
        .into_iter()
        .enumerate()
        .map(|(position, read)| steps.leading(IndexEntries::at(position, short_length), read))
        .collect::<Result<Vec<SelectStatement>, RenderError>>()?;
    let lead = trailing.iter().find_map(TrailingRead::lead).map(|lead| steps.led(lead, walk)).transpose()?;

    let [short, short_count] = WalkMatches::Short.counted(short);
    steps.ctes.cte(short).cte(short_count);
    let filled = vec![WalkMatches::Short.at_least(need)];
    let mut union = steps.walked(WalkMatches::Short, filled, &order, GatedStep::ShortWalk, "answered");
    for branch in leading.into_iter().chain(lead) {
        union.union(UnionType::All, branch);
    }
    match continued {
        Some(continued) => {
            let [continued, continued_count] = WalkMatches::Continued.counted(continued);
            steps.ctes.cte(continued).cte(continued_count);
            let filled = vec![WalkMatches::Short.fewer_than(need), WalkMatches::Continued.at_least(need)];
            union.union(
                UnionType::All,
                steps.walked(WalkMatches::Continued, filled, &order, GatedStep::ContinuedWalk, "continued"),
            );
            steps.fell_short.push(WalkMatches::Continued.fewer_than(need));
        }
        None => steps.fell_short.push(WalkMatches::Short.fewer_than(need)),
    }

    let cover = cover.filter(|_| !taken_whole);
    let walked_gates = steps.fell_short.len();
    if let Some(cover) = &cover {
        steps.fell_short.push(cover.exceeded());
    }
    for read in trailing {
        for branch in steps.indexed(read, walk)? {
            union.union(UnionType::All, branch);
        }
    }
    if let Some(cover) = cover {
        let read_gates = steps.fell_short.split_off(walked_gates).into_iter().skip(1);
        if let Some(passed) = read_gates.reduce(SimpleExpr::and) {
            steps.fell_short.push(cover.covered().or(passed));
        }
    }
    if !taken_whole {
        let mut walk = wrapped(full_walk(walk, source.window, None, &walk.probe, &steps.fell_short)?, "walk");
        named(&mut walk, columns, Total::Absent, GatedStep::FullWalk);
        union.union(UnionType::All, walk);
    }
    union.with_cte(steps.ctes);
    Ok((ProjectedPage { select: union.take(), order }, read_order))
}

/// Cut `select`, ordered as the page is, to the rows of `window` past its
/// first `skipped`: past its offset and `skipped`, or past `skipped` from its
/// cursor, which the selection it reads is already past.
pub(crate) fn cut(select: &mut SelectStatement, window: &PageWindow, skipped: u64) {
    match window.start {
        PageStart::Offset(offset) => {
            select.offset(u64::from(offset).saturating_add(skipped));
        }
        PageStart::Cursor(_) if skipped > 0 => {
            select.offset(skipped);
        }
        PageStart::Cursor(_) => {}
    }
    select.limit(u64::from(window.limit));
}
