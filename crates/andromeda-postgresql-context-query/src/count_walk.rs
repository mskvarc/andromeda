//! The walk a count of an entity query ends on when no read of candidates
//! answers it (clause 6.3.13), and the guard it is read behind.
//!
//! Beside the typed column holding the operand's kind, `q` reads an own value
//! in `value_object`: a structured value, the strings of a `languageMap`, and
//! a JSON literal Property value by the JSON it holds. In a walk those
//! readings join the typed index test in an `OR`, and PostgreSQL then counts
//! from a `BitmapOr` of the typed index and the GIN index over `value_object`
//! and visits the heap, where the typed index alone counts index-only. Among
//! 200 000 Vehicles a count of `speed>100` past the candidate bound takes
//! 38.7 ms with the literal reading and 26.3 ms without.
//!
//! Those readings hold only on an instance holding an Object value, and the
//! literal ones only on an instance holding a JSON literal, so while no
//! current instance of a compared Attribute holds what they read, the walk
//! reads that Attribute without them. The guard deciding so is read in the
//! same statement as the walk, so the count is exact in its own snapshot,
//! writes in flight included.
//!
//! A guard that finds what it probes for answers no total. The guarded
//! Attributes holding an Object value are then read, with whether a JSON
//! literal is among them, and the selection is walked again as a statement of
//! its own behind the guard of the rest. An Attribute holding a literal keeps
//! every reading there, one holding Object values and no literal keeps its
//! structured and `languageMap` readings behind the literal probe, and one
//! holding neither keeps the count its first walk had. Where nothing is left
//! to guard, or that guard finds a value written after the read, the walk
//! reading every value counts, which answers in its own snapshot, so a count
//! runs at most four statements.

use crate::{
    entity_conditions::{GeoFilter, QFilter, build_entity_conditions},
    entity_relations::EntityRelations,
    entity_total::{TotalSource, TrippedCounts, count_over},
    geo_target_planning::geo_target_planning,
    passed_over_planning::passed_over_planning,
};
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_query::{
    error::RenderError,
    q_predicate::value_object_guard::{GuardLevel, Holder, ValueObjectGuard},
    query_names::QueryNames,
};
use andromeda_postgresql_seaquery::{cast::typed_null, pg_type::PostgresType, statement_planning::StatementPlanning};
use sea_query::{CaseStatement, Condition, Expr, IntoCondition, Query, SelectStatement, SimpleExpr};

/// `SELECT COUNT(*)` over the selection under the whole filter, and the guard
/// it is read behind.
#[derive(Debug, Clone)]
pub(crate) struct CountWalk {
    /// The count, its guarded Attributes read without the readings of
    /// `value_object` their level covers when `held` guards it.
    walk: SelectStatement,
    /// Whether some current instance of a guarded Attribute holds what the
    /// probe of its level asks for; `None` for a walk reading every value.
    held: Option<SimpleExpr>,
}

/// The walk a count ends on and the statements run after it when its guard
/// trips.
pub(crate) struct CountWalks {
    /// The walk the count ends on.
    pub(crate) walk: CountWalk,
    /// The statements run when `walk` answers no total; `None` when `walk`
    /// reads every value itself.
    pub(crate) tripped: Option<Box<TrippedCounts>>,
}

impl CountWalk {
    /// The walk counting `source`'s query over `relations` under `whole`,
    /// reading every value.
    pub(crate) fn plain(source: &TotalSource<'_>, relations: EntityRelations, whole: Condition) -> CountWalk {
        CountWalk {
            walk: count_over(relations, source.schema, source.rows.standing(), whole),
            held: None,
        }
    }

    /// The walk counting `source`'s query over `relations`, the readings of
    /// `value_object` `guard` covers left out behind its probes.
    ///
    /// # Errors
    ///
    /// Fails as rendering the query's filter fails: a reference geometry with
    /// no EWKB spelling, or a query-language rule a renderer decides first.
    fn guarded(source: &TotalSource<'_>, relations: &EntityRelations, guard: &ValueObjectGuard) -> Result<CountWalk, RenderError> {
        let typed = build_entity_conditions(
            source.query,
            source.names,
            source.rows,
            source.filtered,
            QFilter::Guarded(guard),
            GeoFilter::Matched,
            source.reading,
        )?;
        Ok(CountWalk {
            walk: count_over(relations.clone(), source.schema, source.rows.standing(), typed),
            held: Some(guard.held(source.schema)),
        })
    }

    /// The walk as the end of a count: the `ELSE` of `gated`, the `CASE` of
    /// the reads tried before it, behind one more arm answering no total when
    /// its guard trips.
    pub(crate) fn ending(self, gated: Option<CaseStatement>) -> SimpleExpr {
        let guarded = match self.held {
            None => gated,
            Some(held) => Some(arm(gated, held, typed_null(PostgresType::Bigint))),
        };
        ended(guarded, self.walk)
    }

    /// The walk as a statement of its own:
    /// `SELECT CASE WHEN <held> THEN NULL ELSE (SELECT COUNT(*) …) END` behind
    /// a guard, the count itself otherwise.
    pub(crate) fn statement(self) -> SelectStatement {
        match self.held {
            None => self.walk,
            Some(_) => Query::select().expr(self.ending(None)).take(),
        }
    }
}

impl CountWalks {
    /// The walks counting `source`'s query over `relations`, `whole` being
    /// its whole filter reading every value. The walk is read behind the
    /// guard of its `q` when it compares the own value of an Attribute under
    /// a test that reads `value_object`, and is the plain walk under `whole`
    /// otherwise.
    ///
    /// # Errors
    ///
    /// Fails as rendering the query's filter fails: a reference geometry with
    /// no EWKB spelling, or a query-language rule a renderer decides first.
    pub(crate) fn of(source: &TotalSource<'_>, relations: &EntityRelations, whole: Condition) -> Result<CountWalks, RenderError> {
        let Some(guard) = value_object_guard(source) else {
            return Ok(CountWalks {
                walk: CountWalk::plain(source, relations.clone(), whole),
                tripped: None,
            });
        };
        Ok(CountWalks {
            walk: CountWalk::guarded(source, relations, &guard)?,
            tripped: Some(Box::new(TrippedCounts {
                holders: guard.holders(source.schema),
                every_reading: count_over(relations.clone(), source.schema, source.rows.standing(), whole),
            })),
        })
    }
}

/// The walk counting `source`'s query after its guard found `holders`, as a
/// statement of its own, behind what the guard still covers once `holders`
/// are known ([`ValueObjectGuard::without`]); `None` when it covers nothing
/// more, or there is no guard.
///
/// # Errors
///
/// Fails as rendering the query's filter fails: a reference geometry with no
/// EWKB spelling, or a query-language rule a renderer decides first.
pub(crate) fn narrowed_walk(source: &TotalSource<'_>, holders: &[Holder]) -> Result<Option<SelectStatement>, RenderError> {
    let Some(remainder) = value_object_guard(source).and_then(|guard| guard.without(holders)) else {
        return Ok(None);
    };
    let relations = EntityRelations::for_count(source.query, &source.names.types, source.schema);
    Ok(Some(CountWalk::guarded(source, &relations, &remainder)?.statement()))
}

/// How the count of `query` is planned, `planning` being how its page plans
/// it. The count is planned with its bound values where its walk reads an
/// Attribute behind the `Object` level of its guard, as it does where `q`
/// compares the Attribute's own value by equality, where its geo-query
/// reads a named `GeoProperty`'s instance rows ([`geo_target_planning`]), and
/// where `q` passes over linked entities ([`passed_over_planning`]).
///
/// That walk reads the equality through the Attribute's typed columns alone,
/// and a generic plan, which estimates an equality with a value it does not
/// know at a handful of rows, walks the matches in a nested loop. The plan
/// cache adopts it after five executions, its estimated cost far below the
/// custom plans'. Among 200 000 Vehicles the count of
/// `status=="parked"|status=="idle"`, 66 971 matches, then takes 100 to
/// 165 ms against 40 to 50 ms planned with its values.
pub(crate) fn count_planning(planning: StatementPlanning, query: &CompiledEntityQuery, names: &QueryNames) -> StatementPlanning {
    let planning = passed_over_planning(geo_target_planning(planning, query, names), &query.selection);
    let highest = guard_of(query, names).and_then(|guard| guard.levels().max());
    match (planning, highest) {
        (StatementPlanning::Cached, Some(GuardLevel::Object)) => StatementPlanning::BoundValues,
        (StatementPlanning::Cached, Some(GuardLevel::Literal) | None)
        | (
            StatementPlanning::BoundValues | StatementPlanning::GatedBranches | StatementPlanning::GenericSerial | StatementPlanning::BoundedStreams,
            Some(GuardLevel::Literal | GuardLevel::Object) | None,
        ) => planning,
    }
}

/// The guard of the readings of `value_object` `source`'s `q` compares,
/// `None` when it compares none a guard covers.
fn value_object_guard(source: &TotalSource<'_>) -> Option<ValueObjectGuard> {
    guard_of(source.query, source.names)
}

/// The guard of the readings of `value_object` `query`'s `q` compares, its
/// names resolved through `names`; `None` when it compares none a guard
/// covers.
fn guard_of(query: &CompiledEntityQuery, names: &QueryNames) -> Option<ValueObjectGuard> {
    query.selection.q.as_ref().and_then(|q| ValueObjectGuard::of(q.reading(), names))
}

/// `gated` with one more arm, `then` where `when` holds, or that arm alone
/// when there is no `gated`.
pub(crate) fn arm(gated: Option<CaseStatement>, when: impl IntoCondition, then: impl Into<SimpleExpr>) -> CaseStatement {
    match gated {
        Some(case) => case.case(when, then),
        None => Expr::case(when, then),
    }
}

/// `last` as the `ELSE` of `gated`, or alone when there is no `gated`.
pub(crate) fn ended(gated: Option<CaseStatement>, last: SelectStatement) -> SimpleExpr {
    match gated {
        Some(case) => case.finally(last).into(),
        None => last.into(),
    }
}

#[cfg(test)]
mod tests {
    use crate::count_walk::{CountWalk, arm};
    use andromeda_postgresql_seaquery::{aggregate::count_all, assert_statement_snapshot};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, PostgresQueryBuilder, Query, SelectStatement};

    fn walk() -> SelectStatement {
        Query::select().expr(count_all()).from(Alias::new("entities")).take()
    }

    fn guarded() -> CountWalk {
        CountWalk {
            walk: walk(),
            held: Some(Expr::col(Alias::new("held"))),
        }
    }

    #[test]
    fn a_walk_reading_every_value_is_the_count_itself() {
        let plain = CountWalk { walk: walk(), held: None };
        assert_eq!(plain.statement().to_string(PostgresQueryBuilder), walk().to_string(PostgresQueryBuilder));
    }

    #[test]
    fn a_guarded_walk_of_its_own_answers_no_total_where_its_guard_holds() {
        assert_statement_snapshot!(
            "count-walk-a-guarded-walk-of-its-own-answers-no-total-where-its-guard-holds",
            guarded().statement()
        );
    }

    /// The guard is the last arm before the walk, so the reads tried before
    /// it answer whatever the guard finds.
    #[test]
    fn a_guarded_walk_ends_the_case_of_the_reads_before_it_behind_its_guard() {
        let gated = arm(
            None,
            Expr::col(Alias::new("few")),
            Query::select().expr(count_all()).from(Alias::new("candidates")).take(),
        );
        assert_statement_snapshot!(
            "count-walk-a-guarded-walk-ends-the-case-of-the-reads-before-it-behind-its-guard",
            Query::select().expr(guarded().ending(Some(gated))).take()
        );
    }
}
