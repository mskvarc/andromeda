//! Statements that read the history of several Entities at once, each row
//! naming the Entity it was read for.
//!
//! A temporal query reads every Entity of its page in one statement rather
//! than one statement per Entity: the identifiers are bound as one array and
//! each Entity's history is read in a LATERAL over it, so every per-Entity
//! read keeps the stream-led index access a read of one Entity has, and the
//! number of statements does not grow with the page. The rows come ordered by
//! the Entity's place in the page first, so the store cuts them into one run
//! per Entity, in the page's order, and decodes each run on its own.
//!
//! The array is costed by a custom plan from the identifiers it holds and by
//! a generic plan as ten, so under `plan_cache_mode = auto` the generic plan
//! of a bound array never looks as cheap as the custom plans and the
//! statement is planned on every execution. A page of one identifier, which
//! every single-Entity retrieve reads, unnests `ARRAY[$n]` instead: both plans
//! count its one element, and the plan cache keeps the generic plan with no
//! setting of its own. A page of several stays one bound array, so the number
//! of statement texts does not grow with the page size, and is planned
//! generically and serially on purpose. It then runs on an idle session opened
//! with those settings, with no transaction of its own to set them. Serial
//! planning changes no plan: the LATERAL is driven by a function scan, which
//! is never a partial path, so the generic plan holds no `Gather`.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_query::history_source::HistoryOf;
use andromeda_postgresql_seaquery::{
    pg_array::array_literal,
    statement_planning::StatementPlanning,
    unnest::{Ordinality, UnnestAliased, unnest_of},
};
use sea_query::{Alias, Expr, Iden, IntoIden, JoinType, Order, Query, SelectStatement, SimpleExpr};

/// The name every statement reading several Entities projects each row's
/// Entity identifier under.
pub const READ_ENTITY_ID: &str = "read_entity_id";

/// Alias `read_entity`: one identifier of the unnested array, which is also
/// the name of its only column.
#[derive(Iden, Clone, Copy)]
#[iden = "read_entity"]
struct ReadEntity;

/// The statement reading `read` for each of `entity_ids`, its rows under
/// `alias`, beside the identifier of the Entity they were read for, the
/// Entities in the order of `entity_ids`.
///
/// `read` is given the Entity of the row it is read for, a column of the
/// unnested array the LATERAL reads, so it narrows every source it reads
/// inside. The caller projects what it reads under `alias` and orders the
/// rows of one Entity after the Entity's place in `entity_ids`, and hands the
/// finished statement to [`in_page_order`], which numbers the places. A page
/// streamed Entity by Entity arrives in the order the page presents it, which
/// an offset page ordered by `id` descending does not share with the
/// identifiers' own order.
///
/// The read ends in `OFFSET 0`, so PostgreSQL keeps it a subquery run once
/// per identifier rather than pulling it up into the outer join. Pulled up,
/// the identifier becomes a join clause the planner may apply last: it then
/// reads every stream of the branch, and runs each stream's page read, before
/// it drops the streams of the Entities the page does not name.
pub(crate) fn each_entity(entity_ids: &[Identifier], alias: impl IntoIden, read: impl FnOnce(&HistoryOf) -> SelectStatement) -> SelectStatement {
    let entity = read_entity();
    let mut read = read(&read_entity_of());
    read.offset(0);
    let mut select = Query::select();
    select.expr_as(entity, Alias::new(READ_ENTITY_ID));
    let identifiers = match entity_ids {
        [entity_id] => array_literal([Expr::val(entity_id.to_string())]),
        [] | [_, _, ..] => Expr::val(entity_ids.iter().map(Identifier::to_string).collect::<Vec<String>>()),
    };
    select
        .from_function(unnest_of(identifiers), ReadEntity)
        .order_by((ReadEntity, Ordinality), Order::Asc)
        .join_lateral(JoinType::Join, read, alias, SimpleExpr::from(true));
    select
}

/// The statement `select`, built over [`each_entity`], with the Entities it
/// unnests numbered by their place in the page: `UNNEST(…) WITH ORDINALITY`,
/// whose position the rows are ordered by first.
#[must_use]
pub fn in_page_order(select: SelectStatement) -> UnnestAliased<SelectStatement> {
    UnnestAliased::new(select).with_record_ordinality(ReadEntity)
}

/// The identifier of the Entity [`each_entity`] reads at a time.
fn read_entity() -> SimpleExpr {
    Expr::col((ReadEntity, ReadEntity))
}

/// The Temporal Evolution [`each_entity`] hands its read, which a condition
/// built ahead of the read names it by.
pub(crate) fn read_entity_of() -> HistoryOf {
    HistoryOf::Entity(read_entity())
}

/// How PostgreSQL may plan a statement [`each_entity`] builds over
/// `entity_ids`: the plan cache's own choice for one identifier, whose
/// generic plan it adopts, and the generic plan without parallel workers for
/// any other number, which the planned sessions run.
#[must_use]
pub const fn entity_read_planning(entity_ids: &[Identifier]) -> StatementPlanning {
    match entity_ids {
        [_] => StatementPlanning::Cached,
        [] | [_, _, ..] => StatementPlanning::GenericSerial,
    }
}

#[cfg(test)]
mod tests {
    use crate::entity_reads::{each_entity, entity_read_planning, in_page_order};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_postgresql_query::history_source::HistoryOf;
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_planning::StatementPlanning, unnest::UnnestAliased};
    use sea_query::{Alias, Asterisk, Expr, ExprTrait, Query, SelectStatement};

    fn ids() -> Vec<Identifier> {
        ["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2"]
            .iter()
            .map(|id| id.parse().expect("a valid identifier"))
            .collect()
    }

    fn read_of(entity_ids: &[Identifier]) -> UnnestAliased<SelectStatement> {
        in_page_order(each_entity(entity_ids, Alias::new("h"), |of| {
            let HistoryOf::Entity(entity) = of else {
                panic!("the read names one Entity: {of:?}");
            };
            Query::select()
                .column(Asterisk)
                .from(Alias::new("t"))
                .and_where(Expr::col(Alias::new("id")).eq(entity.clone()))
                .take()
        }))
    }

    /// Every identifier binds in one array, so the statement's parameters do
    /// not grow with the page, and the read narrows to the unnested column.
    #[test]
    fn every_entity_is_bound_in_one_array_and_read_in_a_lateral() {
        let statement = read_of(&ids());
        assert_statement_snapshot!("entity-reads-every-entity-is-bound-in-one-array-and-read-in-a-lateral", statement);
    }

    /// One identifier binds as the one element of an array constructor, which
    /// a generic plan counts as the one row it is.
    #[test]
    fn one_entity_binds_its_identifier_as_the_element_of_an_array_constructor() {
        let statement = read_of(&ids()[..1]);
        assert_statement_snapshot!("entity-reads-one-entity-binds-its-identifier-as-the-element-of-an-array-constructor", statement);
    }

    #[test]
    fn an_empty_page_reads_an_empty_array_planned_generically() {
        let statement = read_of(&[]);
        assert_statement_snapshot!("entity-reads-an-empty-page-reads-an-empty-array-planned-generically", statement);
    }

    #[test]
    fn several_identifiers_read_under_the_serial_generic_plan() {
        pretty_assertions::assert_eq!(entity_read_planning(&ids()), StatementPlanning::GenericSerial);
    }

    #[test]
    fn no_identifier_reads_under_the_serial_generic_plan() {
        pretty_assertions::assert_eq!(entity_read_planning(&[]), StatementPlanning::GenericSerial);
    }

    #[test]
    fn one_identifier_reads_under_the_plan_cache() {
        pretty_assertions::assert_eq!(entity_read_planning(&ids()[..1]), StatementPlanning::Cached);
    }
}
