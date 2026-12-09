//! How a write merges what its history establishes into the Temporal
//! Evolution an identity row holds.
//!
//! Clause 4.5.6 brings the Temporal Evolution into being with the first
//! history that states the Entity's types, clause 4.8 makes its `createdAt`
//! the instant of that history and its `modifiedAt` the instant of the last
//! modification, and clauses 5.6.11.4 and 5.6.12.4 add the Entity Type names
//! a write states that it does not hold yet to its list, which no operation
//! shortens. A write meeting an identity row that holds an evolution keeps
//! its `createdAt`, never moves its `modifiedAt` back and appends the types it
//! lacks; one meeting a row that holds none brings the evolution into being
//! with what it proposes. Every statement writing the evolution columns over
//! a stored row merges them by these rules, reading the row it locked, so a
//! type or an instant a concurrent writer committed first is kept.

use andromeda_postgresql_schema::current::Entities;
use andromeda_postgresql_seaquery::{
    cast::cast,
    literal::text_literal,
    pg_array::{all, array_cat, array_of_subquery, array_position},
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    unnest::unnest_of,
};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, Iden, IntoIden, Order, Query, SimpleExpr};

/// One type key of the proposed list, `added`, both the unnested relation and
/// its one column.
#[derive(Iden, Clone, Copy)]
#[iden = "added"]
struct Added;

/// What a write proposes for the Temporal Evolution of one identity row.
#[derive(Debug, Clone)]
pub struct ProposedEvolution {
    /// The instant the earliest history of the write is recorded at.
    pub created_at: SimpleExpr,
    /// The instant its latest history is recorded at.
    pub modified_at: SimpleExpr,
    /// The type keys its history states, each once, in the order stated.
    pub type_keys: SimpleExpr,
}

impl ProposedEvolution {
    /// The value each evolution column takes where the write meets the
    /// identity row named `stored`.
    ///
    /// `createdAt` is the stored one, or the proposed one where the row holds
    /// no evolution: an Entity whose current state was written before any
    /// history was recorded, or whose Evolution a clause 5.6.16 deletion
    /// removed. `modifiedAt` is the later of the two: writers whose history is
    /// not applied in entity order (a Temporal API write whose fold stores no
    /// entity row) can commit after a later-stamped one, and that later
    /// instant stays the last modification. The types are the stored ones,
    /// then the proposed ones they lack in the proposed order.
    #[must_use]
    pub fn merged_into(self, stored: impl IntoIden) -> [(Entities, SimpleExpr); 3] {
        let stored = stored.into_iden();
        let held = |column: Entities| Expr::col((stored.clone(), column));
        let ProposedEvolution {
            created_at,
            modified_at,
            type_keys,
        } = self;
        [
            (
                Entities::EvolutionCreatedAt,
                Func::coalesce([held(Entities::EvolutionCreatedAt), created_at]).into(),
            ),
            (
                Entities::EvolutionModifiedAt,
                Func::greatest([held(Entities::EvolutionModifiedAt), modified_at]).into(),
            ),
            (Entities::EvolutionTypeNameKeys, merged_types(held(Entities::EvolutionTypeNameKeys), type_keys)),
        ]
    }
}

/// The `held` types, then those of `proposed` they lack, in the order of
/// `proposed`; a row holding no evolution holds no type yet:
/// `CASE WHEN COALESCE(held, '{}') @> proposed THEN COALESCE(held, '{}') ELSE
/// array_cat(COALESCE(held, '{}'), ARRAY(SELECT added FROM UNNEST(proposed)
/// AS added WHERE added <> ALL(COALESCE(held, '{}')) ORDER BY
/// array_position(proposed, added))) END`.
///
/// A write almost always states types the evolution holds, and a list holding
/// every proposed type is left as it is without running the subquery for the
/// row.
fn merged_types(held: SimpleExpr, proposed: SimpleExpr) -> SimpleExpr {
    let stored: SimpleExpr = Func::coalesce([held, cast(text_literal("{}"), PostgresType::IntegerArray)]).into();
    let mut lacking = Query::select();
    lacking
        .column((Added, Added))
        .from_function(unnest_of(proposed.clone()), Added)
        .and_where(Expr::col((Added, Added)).ne(all(stored.clone())))
        .order_by_expr(array_position(proposed.clone(), Expr::col((Added, Added))), Order::Asc);
    CaseStatement::new()
        .case(stored.clone().array_contains(proposed), stored.clone())
        .finally(array_cat(stored, array_of_subquery(lacking)))
        .into()
}

#[cfg(test)]
mod tests {
    use crate::evolution_merge::ProposedEvolution;
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Expr, Query};

    #[test]
    fn a_merge_keeps_the_creation_never_moves_the_modification_back_and_appends_the_lacking_types() {
        let proposed = ProposedEvolution {
            created_at: Expr::col((Alias::new("excluded"), Entities::EvolutionCreatedAt)),
            modified_at: Expr::col((Alias::new("excluded"), Entities::EvolutionModifiedAt)),
            type_keys: Expr::col((Alias::new("excluded"), Entities::EvolutionTypeNameKeys)),
        };
        let mut update = Query::update();
        update.table(Entities::Table).values(proposed.merged_into(Entities::Table));
        assert_statement_snapshot!(
            "evolution-merge-a-merge-keeps-the-creation-never-moves-the-modification-back-and-appends-the-lacking-types",
            update
        );
    }
}
