//! The rewrite of the search row of each Entity a batch update wrote.
//!
//! The row is rewritten only where a projected column differs from what is
//! stored, so a value-only write and a move leave it and every search index
//! untouched, and the rewrite returns both images of every row it rewrote for
//! the type memberships and the discovery census to read.

use crate::entity::write::{
    staging::projected,
    statement_ctes::{Ents, Proj},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_schema::current::{Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    pg_operator::PgBinaryOperator,
    returning_image::{New, Old},
};
use sea_query::{Cond, Expr, ExprTrait, Query, SimpleExpr, UpdateStatement};

/// The rewrite of the search row of each entity the anchor landed, `srch`:
/// every projected column written where any of them differs from what is
/// stored, returning both images of each row it rewrote.
pub(super) fn search_rewrite(target: &ContextTarget) -> UpdateStatement {
    let mut search = Query::update();
    search.table(table_of(target, EntitySearch::Table));
    for column in SEARCH_COLUMNS {
        search.value(column, projected(column));
    }
    let changed = SEARCH_COLUMNS.into_iter().fold(Cond::any(), |changed, column| {
        changed.add(SimpleExpr::from(Expr::col((EntitySearch::Table, column))).distinct_from(projected(column)))
    });
    search.from(Ents).from(Proj).cond_where(
        Cond::all()
            .add(Expr::col((Proj, Entities::Id)).equals((Ents, Entities::Id)))
            .add(Expr::col((EntitySearch::Table, EntitySearch::EntityKey)).equals((Ents, Entities::EntityKey)))
            .add(changed),
    );
    search.returning(Query::returning().exprs([
        Expr::col((EntitySearch::Table, EntitySearch::EntityKey)),
        Expr::col((Ents, Entities::Id)),
        Expr::col((Old, EntitySearch::EntityTypeNameKeys)),
        Expr::col((New, EntitySearch::EntityTypeNameKeys)),
        Expr::col((Old, EntitySearch::AttributeInstanceNameKeys)),
        Expr::col((New, EntitySearch::AttributeInstanceNameKeys)),
        Expr::col((Old, EntitySearch::AttributeInstanceKinds)),
        Expr::col((New, EntitySearch::AttributeInstanceKinds)),
    ]));
    search
}

/// The six `entity_search` columns the update projects, each written and
/// guarded by the same list so no column can be rewritten without being
/// compared, or compared without being written.
const SEARCH_COLUMNS: [EntitySearch; 6] = [
    EntitySearch::EntityTypeNameKeys,
    EntitySearch::AttributeNameKeys,
    EntitySearch::AttributeInstanceNameKeys,
    EntitySearch::AttributeInstanceKinds,
    EntitySearch::ScopePaths,
    EntitySearch::VerbatimScopePaths,
];
