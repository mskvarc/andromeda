//! Reading the types entities carry from their search rows.
//!
//! The search row names every type of its entity by its dictionary key, so the
//! types are known without reading the Entity's attributes.

use crate::{
    entity::{
        dictionary_join::{TypeName, join_type_name},
        mapper::{stored_type_name, stored_uri},
        repo::EntityRepository,
    },
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_postgresql_branch::table_of;
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_schema::{
    current::{E, Entities, EntitySearch},
    name_dictionary::EntityTypeNames,
};
use andromeda_postgresql_seaquery::pg_array::{any, is_any_of};
use sea_query::{Expr, ExprTrait, Iden, JoinType, Order, Query, SelectStatement, SimpleExpr};
use sqlx::Row;
use std::collections::HashMap;

/// Alias `s` for the entity's search row.
#[derive(Iden, Clone, Copy)]
#[iden = "s"]
pub(crate) struct Search;

/// One row per type the entity carries:
///
/// ```sql
/// SELECT n.name
/// FROM entities e JOIN entity_search s ON s.entity_key = e.entity_key
/// JOIN entity_type_names n ON n.entity_type_name_key = ANY(s.entity_type_name_keys)
/// WHERE e.id = $1 ORDER BY n.name
/// ```
///
/// An entity always carries a type, so no row means no entity. The types are
/// a set (clause 4.6.3 gives them no order); they are listed by name so every
/// read of one entity lists them alike.
pub(crate) fn entity_types_statement(target: &ContextTarget, id: &str) -> SelectStatement {
    let mut statement = types_statement(target, Expr::col((E, Entities::Id)).eq(id));
    statement.order_by((TypeName, EntityTypeNames::Name), Order::Asc);
    statement
}

/// One row per type each of the entities `ids` names carries, in no order, beside the
/// identifier of the entity.
fn types_of_entities_statement(target: &ContextTarget, ids: &[Identifier]) -> SelectStatement {
    let identified = is_any_of(Expr::col((E, Entities::Id)), ids.iter().map(ToString::to_string));
    let mut statement = types_statement(target, identified);
    statement.column((E, Entities::Id));
    statement
}

/// One row per type each entity `identified` selects carries, in no order,
/// the entity's search row under the alias [`Search`].
pub(crate) fn types_statement(target: &ContextTarget, identified: SimpleExpr) -> SelectStatement {
    let mut statement = Query::select();
    statement
        .column((TypeName, EntityTypeNames::Name))
        .from_as(table_of(target, Entities::Table), E)
        .join_as(
            JoinType::InnerJoin,
            table_of(target, EntitySearch::Table),
            Search,
            Expr::col((Search, EntitySearch::EntityKey)).equals((E, Entities::EntityKey)),
        );
    join_type_name(&mut statement, JoinType::InnerJoin, any(Expr::col((Search, EntitySearch::EntityTypeNameKeys))));
    statement.and_where(identified);
    statement
}

impl EntityRepository {
    /// The expanded types of the entity `id` names, or `None` when there is
    /// none.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails or a stored type name
    /// does not read back as one.
    pub async fn entity_types(&self, target: &ContextTarget, id: &Identifier) -> Result<Option<Vec<EntityTypeName>>, ContextStoreError> {
        let rows = self.fetch_on(PoolLane::Whole, &entity_types_statement(target, id.as_str())).await?;
        if rows.is_empty() {
            return Ok(None);
        }
        rows.iter()
            .map(|row| stored_type_name(row.try_get::<&str, _>(0)?))
            .collect::<Result<Vec<_>, ContextStoreError>>()
            .map(Some)
    }

    /// The expanded types of each of the entities `ids` names, by its identifier. One
    /// there is no entity of has no entry.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the read fails, or a stored type name or
    /// identifier does not read back as one.
    pub async fn types_of_entities(&self, target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, Vec<EntityTypeName>>, ContextStoreError> {
        let mut types: HashMap<Identifier, Vec<EntityTypeName>> = HashMap::with_capacity(ids.len());
        for row in self.fetch_on(PoolLane::Reads, &types_of_entities_statement(target, ids)).await? {
            let id: Identifier = stored_uri(row.try_get(1)?)?;
            types.entry(id).or_default().push(stored_type_name(row.try_get::<&str, _>(0)?)?);
        }
        Ok(types)
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::entity_types::{entity_types_statement, types_of_entities_statement};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;

    /// The types of many entities are read in one statement, each beside its entity.
    #[test]
    fn the_types_of_several_entities_are_read_in_one_statement() {
        let ids = ["urn:ngsi-ld:T:1", "urn:ngsi-ld:T:2"].map(|id| id.parse().expect("a valid identifier"));
        assert_statement_snapshot!(
            "entity-types-the-types-of-several-entities-are-read-in-one-statement",
            types_of_entities_statement(&ContextTarget::Live, &ids)
        );
    }

    #[test]
    fn the_types_are_read_from_the_search_row_by_identifier() {
        assert_statement_snapshot!(
            "entity-types-the-types-are-read-from-the-search-row-by-identifier",
            entity_types_statement(&ContextTarget::Live, "urn:ngsi-ld:T:1")
        );
    }
}
