//! The branches of a gated page as they are added in the order the page tries
//! them, the CTEs they read and the gates each later branch inherits from the
//! steps before it.
//!
//! An index branch is cut from its read's candidates as the read's
//! [`IndexCut`] says. A sorted branch narrows the selection to them under the
//! filters they do not answer and sorts what is left. A walked branch, for
//! the box hits of a geo-query on an uncounted page, which hold every match
//! of the walks' probe and Entities that fail it besides, walks the selection
//! narrowed to them in page order as the full walk walks it, each probed, and
//! stops at the page. Among 200 000 located Entities of three types, the page
//! of 100 stations within 500 m of a point is walked from its box hits in
//! 1.85 ms, where judging and looking up every box hit of every type takes
//! 5.35 ms. A counted page needs every match for its total, so it sorts the
//! box hits, each probed for the geo-query.

use crate::{
    entity_page::{GATED_STEP_COLUMN, GatedStep, StepColumn, TOTAL_COUNT_COLUMN},
    gated_page::{GatedColumns, PageSource, cut},
    gated_reads::{IndexCut, IndexRead, LeadingRead, TrailingRead},
    page_walk::{PageWalk, full_walk},
};
use andromeda_ngsi_ld_query::count_policy::CountPolicy;
use andromeda_postgresql_query::{
    error::RenderError,
    one_time_gate::{CandidateBound, index_entries::IndexEntries, narrowed_to, walk_matches::WalkMatches, wrapped},
    sort_key::KeyOrder,
};
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::aggregate::count_over_all;
use sea_query::{Alias, Condition, Expr, SelectStatement, SimpleExpr, Value, WithClause};

/// The CTEs a gated page reads and the gates of its steps so far, as its
/// branches are added in the order the page tries them.
pub(crate) struct GatedSteps<'p, 'a> {
    /// The statement the page is cut from.
    source: &'p PageSource<'a>,
    /// What the page's rows carry.
    columns: GatedColumns,
    /// The entry counts, candidates and walk matches the branches read, and
    /// the counts stored beside the candidates and the walk matches.
    pub(crate) ctes: WithClause,
    /// One gate per step so far, each holding when that step fell short of
    /// the page, so each later step runs only when every earlier one did.
    pub(crate) fell_short: Vec<SimpleExpr>,
}

impl<'p, 'a> GatedSteps<'p, 'a> {
    /// The steps of a page of `source` whose rows carry what `columns` asks
    /// for, before any is added.
    pub(crate) fn new(source: &'p PageSource<'a>, columns: GatedColumns) -> GatedSteps<'p, 'a> {
        GatedSteps {
            source,
            columns,
            ctes: WithClause::new(),
            fell_short: Vec::new(),
        }
    }

    /// The branch that cuts the page from the candidates of `read`, open when
    /// every earlier step fell short and the entries `cte` counts of them stay
    /// within its bound. The CTE holding that count is added, and past the
    /// bound a gate every later step shares. The candidates are read only when
    /// the branch opens.
    pub(crate) fn leading(&mut self, cte: IndexEntries, read: LeadingRead) -> Result<SelectStatement, RenderError> {
        let keys = narrowed_to(self.source.rows.entity_key_column(), read.candidates);
        let narrowed = self.fell_short.iter().cloned().fold(read.narrowed.add(keys), Condition::add).add(cte.within());
        self.fell_short.push(cte.beyond());
        let (indexed, _) = self.source.page(narrowed, self.source.window)?;
        let mut indexed = indexed.select;
        named(&mut indexed, self.columns, Total::Counted, GatedStep::Candidates);
        self.ctes.cte(cte.counted(read.entries));
        Ok(wrapped(indexed, "indexed"))
    }

    /// The branch that cuts the page from the candidates of `trailing`, read
    /// up to its bound, open when every earlier step fell short and the read
    /// stays within the bound. The CTE the read stores is added, beside the
    /// count its gates read when the bound stops it, and past its bound a
    /// gate every later step shares.
    ///
    /// A walked read's candidates are walked as `walk` walks the selection,
    /// and a sorted read's are sorted under the filters they do not answer.
    pub(crate) fn indexed(&mut self, trailing: TrailingRead, walk: &PageWalk<'_>) -> Result<SelectStatement, RenderError> {
        let TrailingRead {
            stored: cte,
            read: IndexRead { candidates, bound, cut },
        } = trailing;
        // clone: every later step stays gated on the steps before this one
        let mut gates = self.fell_short.clone();
        let read = bound.read(candidates);
        match bound {
            CandidateBound::AtMost(most) => {
                gates.push(cte.within(most));
                self.fell_short.push(cte.beyond(most));
                let [stored, count] = cte.counted(read);
                self.ctes.cte(stored).cte(count);
            }
            CandidateBound::Whole => {
                self.ctes.cte(cte.stored(read));
            }
        }
        match cut {
            IndexCut::Walked => {
                let keys = narrowed_to(walk.source.rows.entity_key_column(), cte.keys(Entities::EntityKey));
                let mut walked = wrapped(full_walk(walk, self.source.window, Some(&keys), &gates)?, "indexed");
                named(&mut walked, self.columns, Total::Absent, GatedStep::Candidates);
                Ok(walked)
            }
            IndexCut::Sorted(narrowed) => {
                let keys = narrowed_to(self.source.rows.entity_key_column(), cte.keys(Entities::EntityKey));
                let narrowed = gates.into_iter().fold(narrowed.add(keys), Condition::add);
                let (indexed, _) = self.source.page(narrowed, self.source.window)?;
                let mut indexed = indexed.select;
                named(&mut indexed, self.columns, Total::Counted, GatedStep::Candidates);
                Ok(wrapped(indexed, "indexed"))
            }
        }
    }

    /// The branch `alias` that cuts the page from the walk matches `matches`
    /// holds, ordered as `order` orders the page, open when every earlier
    /// step fell short and each of `gates` holds, its rows naming `step`.
    pub(crate) fn walked(&self, matches: WalkMatches, gates: Vec<SimpleExpr>, order: &[(Alias, KeyOrder)], step: GatedStep, alias: &str) -> SelectStatement {
        let mut answered = matches.rows();
        named(&mut answered, self.columns, Total::Absent, step);
        for gate in self.fell_short.iter().cloned().chain(gates) {
            answered.and_where(gate);
        }
        for (column, key_order) in order {
            key_order.order_by(&mut answered, Expr::col(column.clone()));
        }
        cut(&mut answered, self.source.window, 0);
        wrapped(answered.take(), alias)
    }
}

/// Whether a gated branch's rows carry the total.
#[derive(Clone, Copy)]
pub(crate) enum Total {
    /// The branch read every candidate, so it counts its rows before the
    /// window cuts them.
    Counted,
    /// The branch saw part of the selection: a null `bigint`, so the union's
    /// column takes the type of the index branches' count.
    Absent,
}

/// Project on `branch` what `columns` asks the rows of a gated page to carry:
/// the total as `total` says the branch can, and `step` as the step that
/// answered.
pub(crate) fn named(branch: &mut SelectStatement, columns: GatedColumns, total: Total, step: GatedStep) {
    match (columns.total, total) {
        (CountPolicy::Emit, Total::Counted) => {
            branch.expr_as(count_over_all(), Alias::new(TOTAL_COUNT_COLUMN));
        }
        (CountPolicy::Emit, Total::Absent) => {
            branch.expr_as(Expr::val(Value::BigInt(None)), Alias::new(TOTAL_COUNT_COLUMN));
        }
        (CountPolicy::Omit, Total::Counted | Total::Absent) => {}
    }
    match columns.step {
        StepColumn::Named => {
            branch.expr_as(step_value(step), Alias::new(GATED_STEP_COLUMN));
        }
        StepColumn::Unnamed => {}
    }
}

/// The `smallint` a branch names itself by.
fn step_value(step: GatedStep) -> SimpleExpr {
    Expr::val(Value::SmallInt(Some(step as i16)))
}
