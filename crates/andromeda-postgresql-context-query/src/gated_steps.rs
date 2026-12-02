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
//!
//! A term's matches on an uncounted page in identifier order are cut both
//! ways behind a verdict stored beside their count
//! ([`CutChoice`]): the walk of the selection's members past one hash of the
//! term's matches, each member among them probed for the rest of the filter,
//! or the sorted cut. The walk passes members in proportion to how far the
//! members outnumber the page's matches, which the verdict estimates from the
//! first candidates read as the walk reads its members, and the sorted cut
//! looks each candidate up, so the verdict walks when the matches are many.
//! The first keyed term's walk also leads the page before its short walk
//! ([`GatedSteps::led`]), behind the same verdict and a stored row on whether
//! the candidates' table changed little since its last vacuum, which the
//! term's read after the walks stores beside its count. That read gathers
//! its candidates into one array, counted by its cardinality, which the
//! lead, the verdict's sample and both branches of its cut take as stored
//! ([`CandidateForm::Array`]).

use crate::{
    entity_page::{GATED_STEP_COLUMN, GatedStep, StepColumn, TOTAL_COUNT_COLUMN},
    gated_page::{GatedColumns, PageSource, cut},
    gated_reads::{ChosenCut, HashedLead, IndexCut, IndexRead, TrailingRead},
    leading_branch::LeadingBranch,
    page_walk::{PageWalk, full_walk},
    walked_cut::{CANDIDATE_CENTIMICROS, HashedWalk, sampled_matches, settled_candidates},
};
use andromeda_ngsi_ld_query::count_policy::CountPolicy;
use andromeda_postgresql_query::{
    error::RenderError,
    one_time_gate::{
        CandidateBound,
        candidates::{CandidateForm, Candidates},
        cut_choice::CutChoice,
        index_entries::IndexEntries,
        narrowed_to_array,
        walk_matches::WalkMatches,
        wrapped,
    },
    sort_key::KeyOrder,
};
use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::aggregate::count_over_all;
use sea_query::{Alias, Condition, Expr, SelectStatement, SimpleExpr, Value, WithClause};
use std::iter::once;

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
    pub(crate) fn leading(&mut self, cte: IndexEntries, read: LeadingBranch) -> Result<SelectStatement, RenderError> {
        let keys = narrowed_to_array(self.source.rows.entity_key_column(), read.keys);
        let narrowed = self.fell_short.iter().cloned().fold(read.narrowed.add(keys), Condition::add).add(cte.within());
        self.fell_short.push(cte.beyond());
        let (indexed, _) = self.source.page(narrowed, self.source.window)?;
        let mut indexed = indexed.select;
        named(&mut indexed, self.columns, Total::Counted, GatedStep::Candidates);
        self.ctes.cte(cte.counted(read.entries));
        Ok(wrapped(indexed, "indexed"))
    }

    /// The branches that cut the page from the candidates of `trailing`, read
    /// up to its bound, open when every earlier step fell short and the read
    /// stays within the bound. The CTE the read stores is added, beside the
    /// count its gates read when the bound stops it, and past its bound a
    /// gate every later step shares.
    ///
    /// A walked read's candidates are walked as `walk` walks the selection,
    /// and a sorted read's are sorted under the filters they do not answer,
    /// one branch each. A chosen read adds the verdict on its cut beside its
    /// count, and two branches, of which the verdict opens one: the walk of
    /// the selection past one hash of the candidates, each member among them
    /// probed for the filters they do not answer, and the sorted cut. Each
    /// gate on the verdict tests the bound first. A led read, the first keyed
    /// term's, chooses the same way, and stores beside its verdict the row on
    /// whether its table settled, which the lead's gates read
    /// ([`GatedSteps::led`]).
    pub(crate) fn indexed(&mut self, trailing: TrailingRead, walk: &PageWalk<'_>) -> Result<Vec<SelectStatement>, RenderError> {
        let form = trailing.read.form();
        let TrailingRead {
            stored: cte,
            read: IndexRead { candidates, bound, cut },
        } = trailing;
        // clone: every later step stays gated on the steps before this one
        let mut gates = self.fell_short.clone();
        let read = bound.read(candidates);
        let most = match bound {
            CandidateBound::AtMost(most) => {
                self.fell_short.push(cte.beyond(most));
                let [stored, count] = match form {
                    CandidateForm::Rows => cte.counted(read),
                    CandidateForm::Array => cte.gathered(read),
                };
                self.ctes.cte(stored).cte(count);
                Some(most)
            }
            CandidateBound::Whole => {
                self.ctes.cte(cte.stored(read));
                None
            }
        };
        match (cut, most) {
            (IndexCut::Chosen(chosen), Some(most)) => self.chosen(cte, form, most, chosen, gates, walk),
            (IndexCut::Led(chosen), Some(most)) => {
                self.ctes.cte(CutChoice::of(cte).settled(settled_candidates(self.source.schema)));
                self.chosen(cte, form, most, chosen, gates, walk)
            }
            (IndexCut::Walked, most) => {
                gates.extend(most.map(|most| cte.within(most)));
                let keys = cte.narrowing(form, walk.source.rows.entity_key_column(), Entities::EntityKey);
                Ok(vec![self.walked_cut(walk, &keys, &walk.probe, &gates)?])
            }
            (IndexCut::Sorted(narrowed) | IndexCut::Chosen(ChosenCut { sorted: narrowed, .. }) | IndexCut::Led(ChosenCut { sorted: narrowed, .. }), most) => {
                gates.extend(most.map(|most| cte.within(most)));
                Ok(vec![self.sorted_cut(cte, form, narrowed, gates)?])
            }
        }
    }

    /// The branch that walks the selection as `walk` walks it past one hash
    /// of the first keyed term's candidates `lead` names, each member among
    /// them probed for the rest of the filter, open when every earlier step
    /// fell short and the lead's gate holds: the candidates' table changed
    /// little since its last vacuum, as its statistics estimate, the read
    /// stayed within its bound and the verdict, which probes a sample of the
    /// candidates for the rest of the filter, walks. The complement of that gate joins the gates every later
    /// step shares. The term's read after the walks stores the CTEs both
    /// gates read.
    pub(crate) fn led(&mut self, lead: HashedLead<'_>, walk: &PageWalk<'_>) -> Result<SelectStatement, RenderError> {
        let HashedLead { stored, form, most, probe } = lead;
        let choice = CutChoice::of(stored);
        let membership = stored.hashed(form, walk.source.rows.entity_key_column(), Entities::EntityKey);
        let gates: Vec<SimpleExpr> = self.fell_short.iter().cloned().chain(once(choice.leads(most))).collect();
        let walked = self.walked_cut(walk, &membership, probe, &gates)?;
        self.fell_short.push(choice.unwalked(most));
        Ok(walked)
    }

    /// The two branches of the chosen cut of the candidates `cte` stores in
    /// `form`, read up to `most`, each open when every step before it fell short, as
    /// `gates` say, and the verdict stored beside the candidates' count
    /// chooses it.
    fn chosen(
        &mut self,
        cte: Candidates,
        form: CandidateForm,
        most: u64,
        chosen: ChosenCut,
        gates: Vec<SimpleExpr>,
        walk: &PageWalk<'_>,
    ) -> Result<Vec<SelectStatement>, RenderError> {
        let ChosenCut {
            sorted,
            walked: HashedWalk { probe, members, weight },
        } = chosen;
        let choice = CutChoice::of(cte);
        // clone: the walk probes its members as the sample probes the candidates
        let kept = sampled_matches(walk, choice.sample(form, Entities::EntityKey), probe.clone())?;
        self.ctes.cte(choice.stored(kept, *members, CANDIDATE_CENTIMICROS, weight));
        let membership = cte.hashed(form, walk.source.rows.entity_key_column(), Entities::EntityKey);
        // clone: the sorted branch is gated on the same earlier steps
        let walked_gates: Vec<SimpleExpr> = gates.iter().cloned().chain(once(choice.walked(most))).collect();
        let walked = self.walked_cut(walk, &membership, &probe, &walked_gates)?;
        let sorted_gates = gates.into_iter().chain(once(choice.sorted(most))).collect();
        Ok(vec![walked, self.sorted_cut(cte, form, sorted, sorted_gates)?])
    }

    /// The branch that walks the selection as `walk` walks it, narrowed by
    /// `narrowing`, each Entity probed for `probe`, behind `gates`. It sees
    /// part of the candidates, so its rows carry no total.
    fn walked_cut(&self, walk: &PageWalk<'_>, narrowing: &SimpleExpr, probe: &Condition, gates: &[SimpleExpr]) -> Result<SelectStatement, RenderError> {
        let mut walked = wrapped(full_walk(walk, self.source.window, Some(narrowing), probe, gates)?, "indexed");
        named(&mut walked, self.columns, Total::Absent, GatedStep::Candidates);
        Ok(walked)
    }

    /// The branch that sorts the candidates `cte` stores in `form` under
    /// `narrowed`, behind `gates`. It reads every candidate before it cuts
    /// the window, so its rows carry the total.
    fn sorted_cut(&self, cte: Candidates, form: CandidateForm, narrowed: Condition, gates: Vec<SimpleExpr>) -> Result<SelectStatement, RenderError> {
        let keys = cte.narrowing(form, self.source.rows.entity_key_column(), Entities::EntityKey);
        let narrowed = gates.into_iter().fold(narrowed.add(keys), Condition::add);
        let (indexed, _) = self.source.page(narrowed, self.source.window)?;
        let mut indexed = indexed.select;
        named(&mut indexed, self.columns, Total::Counted, GatedStep::Candidates);
        Ok(wrapped(indexed, "indexed"))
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
