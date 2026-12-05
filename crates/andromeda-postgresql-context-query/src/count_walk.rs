//! The walk a count of an entity query ends on when no read of candidates
//! answers it (clause 6.3.13), and the guard it is read behind.
//!
//! `q` reads a JSON literal Property value by the JSON it holds, so every
//! comparison of an own value carries a literal reading beside its typed one.
//! In a walk the literal reading joins the typed index test in an `OR`, and
//! PostgreSQL then counts from a `BitmapOr` of the typed index and the GIN
//! index over `value_object` and visits the heap, where the typed index alone
//! counts index-only. Among 200 000 Vehicles a count of `speed>100` past the
//! candidate bound takes 38.7 ms with the literal reading and 26.3 ms without.
//!
//! A literal reading holds only on an instance whose own value is a JSON
//! literal, so while no current instance of a compared Attribute holds one,
//! the walk reads that Attribute without it. The guard deciding so is read in
//! the same statement as the walk, so the count is exact in its own snapshot,
//! writes in flight included.
//!
//! A guard that finds a JSON literal answers no total. The guarded Attributes
//! holding one are then read, and the selection is walked again as a
//! statement of its own, keeping the literal readings of those Attributes
//! alone, behind the guard of the rest, so an Attribute holding no literal
//! keeps the index-only count. Where every guarded Attribute holds one, or
//! that guard finds a literal written after the read, the walk reading every
//! literal counts, which answers in its own snapshot, so a count runs at most
//! four statements.

use crate::{
    entity_conditions::{GeoFilter, QFilter, build_entity_conditions},
    entity_relations::EntityRelations,
    entity_total::{LiteralCounts, TotalSource, count_over},
};
use andromeda_postgresql_query::{error::RenderError, q_predicate::literal_guard::LiteralGuard};
use andromeda_postgresql_seaquery::{cast::typed_null, pg_type::PostgresType};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{CaseStatement, Condition, Expr, IntoCondition, Query, SelectStatement, SimpleExpr};

/// `SELECT COUNT(*)` over the selection under the whole filter, and the guard
/// it is read behind.
#[derive(Debug, Clone)]
pub(crate) struct CountWalk {
    /// The count, its guarded Attributes read without their JSON literal
    /// readings when `held` guards it.
    walk: SelectStatement,
    /// Whether some current instance of a guarded Attribute holds a JSON
    /// literal; `None` for a walk reading every literal.
    held: Option<SimpleExpr>,
}

/// The walk a count ends on and the statements run after it when its guard
/// finds a JSON literal.
pub(crate) struct CountWalks {
    /// The walk the count ends on.
    pub(crate) walk: CountWalk,
    /// The statements run when `walk` answers no total; `None` when `walk`
    /// reads every literal itself.
    pub(crate) literal: Option<Box<LiteralCounts>>,
}

impl CountWalk {
    /// The walk counting `source`'s query over `relations` under `whole`,
    /// reading every JSON literal.
    pub(crate) fn plain(source: &TotalSource<'_>, relations: EntityRelations, whole: Condition) -> CountWalk {
        CountWalk {
            walk: count_over(relations, source.schema, source.rows.standing(), whole),
            held: None,
        }
    }

    /// The walk counting `source`'s query over `relations`, the JSON literal
    /// readings `guard` covers left out behind its probes.
    ///
    /// # Errors
    ///
    /// Fails as rendering the query's filter fails: a reference geometry with
    /// no EWKB spelling, or a query-language rule a renderer decides first.
    fn guarded(source: &TotalSource<'_>, relations: &EntityRelations, guard: &LiteralGuard) -> Result<CountWalk, RenderError> {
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
    /// its guard finds a JSON literal.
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
    /// its whole filter reading every JSON literal: behind the guard of its
    /// `q` when it compares the own value of an Attribute under a test that
    /// reads a JSON literal, the plain walk under `whole` otherwise.
    ///
    /// # Errors
    ///
    /// Fails as rendering the query's filter fails: a reference geometry with
    /// no EWKB spelling, or a query-language rule a renderer decides first.
    pub(crate) fn of(source: &TotalSource<'_>, relations: &EntityRelations, whole: Condition) -> Result<CountWalks, RenderError> {
        let Some(guard) = literal_guard(source) else {
            return Ok(CountWalks {
                walk: CountWalk::plain(source, relations.clone(), whole),
                literal: None,
            });
        };
        Ok(CountWalks {
            walk: CountWalk::guarded(source, relations, &guard)?,
            literal: Some(Box::new(LiteralCounts {
                holders: guard.holders(source.schema),
                every_literal: count_over(relations.clone(), source.schema, source.rows.standing(), whole),
            })),
        })
    }
}

/// The walk counting `source`'s query after its guard found JSON literals in
/// `holders`, as a statement of its own: the literal readings of `holders`
/// kept, those of the other guarded Attributes left out behind their probes;
/// `None` when the guard covers no Attribute `holders` does not name, or
/// there is no guard.
///
/// # Errors
///
/// Fails as rendering the query's filter fails: a reference geometry with no
/// EWKB spelling, or a query-language rule a renderer decides first.
pub(crate) fn narrowed_walk(source: &TotalSource<'_>, holders: &[AttributeNameKey]) -> Result<Option<SelectStatement>, RenderError> {
    let Some(remainder) = literal_guard(source).and_then(|guard| guard.without(holders)) else {
        return Ok(None);
    };
    let relations = EntityRelations::for_count(source.query, &source.names.types, source.schema);
    Ok(Some(CountWalk::guarded(source, &relations, &remainder)?.statement()))
}

/// The guard of the JSON literals `source`'s `q` compares, `None` when it
/// compares none a guard covers.
fn literal_guard(source: &TotalSource<'_>) -> Option<LiteralGuard> {
    source.query.selection.q.as_ref().and_then(|q| LiteralGuard::of(q.reading(), source.names))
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
    fn a_walk_reading_every_literal_is_the_count_itself() {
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
