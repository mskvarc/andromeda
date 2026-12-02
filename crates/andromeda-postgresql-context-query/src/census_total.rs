//! The total of a selection by one entity type alone, and the bound on a
//! selection by type, read from the discovery census.
//!
//! The census counts the Entities whose search row carries each type, kept
//! by the statements that write the search rows in the same statement, so a
//! count is exact in every snapshot. A selection by one type with nothing else
//! narrowing it ([`EntitySelection::sole_type`]) matches the Entities of that
//! type that stand (clause 4.22): the census count less those whose
//! `expiresAt` has passed, which keep their search row until the expiry sweep
//! deletes them. The expired Entities are the few the partial index on
//! `expires_at` holds, each probed for the type on its search row by key.
//! Counting the type's members instead reads every member: a request
//! counting 500 000 Sensors that way takes 106 ms, and 1.5 ms from the
//! census.
//!
//! Any selection whose selectors each name a type holds no more Entities than
//! the census counts of the types every selected Entity carries one of
//! ([`covering_type_keys`]), summed ([`census_count`]).
//!
//! [`EntitySelection::sole_type`]: andromeda_ngsi_ld_query::entity_selection::EntitySelection::sole_type

use andromeda_ngsi_ld_query::{entity::compiled::CompiledEntityQuery, standing_instant::StandingInstant, type_selection::TypeSelection};
use andromeda_postgresql_query::{query_names::QueryNames, standing_instant::instant_of};
use andromeda_postgresql_schema::{
    census::EntityTypeCensus,
    current::{Entities, EntitySearch},
};
use andromeda_postgresql_seaquery::{
    aggregate::count_all,
    branch::qualified,
    cast::cast,
    literal::int_literal,
    operator::array_contains_key,
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
};
use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
use sea_query::{DynIden, Expr, ExprTrait, Func, Query, SelectStatement, SimpleExpr};

/// The dictionary key of the one type `query` selects every Entity of, when
/// nothing else narrows the selection and the type was ever recorded.
///
/// A type the dictionary never recorded has no Entity and no census row, and
/// its selection is answered without reading either.
#[must_use]
pub(crate) fn census_counted_type(query: &CompiledEntityQuery, names: &QueryNames) -> Option<EntityTypeNameKey> {
    query.selection.sole_type().and_then(|entity_type| names.types.get_str(entity_type.as_str()))
}

/// The number of Entities of the type keyed `entity_type` that stand at
/// `standing`, in the branch `schema` (`None` for the live branch):
///
/// ```sql
/// SELECT (SELECT COALESCE(SUM(entity_delta)::bigint, 0) FROM entity_type_census
///         WHERE entity_type_name_key = k)
///      - (SELECT COUNT(*) FROM entities JOIN entity_search USING (entity_key)
///         WHERE entities.expires_at <= <standing>
///           AND entity_search.entity_type_name_keys @> ARRAY[k])
/// ```
///
/// The key is inlined, as every type key is, so each type's count is a
/// statement of its own and the planner reads the expired Entities from the
/// statistics of their index.
#[must_use]
pub(crate) fn census_total(entity_type: EntityTypeNameKey, schema: Option<&DynIden>, standing: StandingInstant) -> SelectStatement {
    let counted = census_sum(schema, Expr::col(EntityTypeCensus::EntityTypeNameKey).eq(type_key(entity_type)));
    let expired = Query::select()
        .expr(count_all())
        .from(qualified(schema, Entities::Table))
        .inner_join(
            qualified(schema, EntitySearch::Table),
            Expr::col((EntitySearch::Table, EntitySearch::EntityKey)).equals((Entities::Table, Entities::EntityKey)),
        )
        .and_where(Expr::col((Entities::Table, Entities::ExpiresAt)).lte(instant_of(standing)))
        .and_where(array_contains_key(
            Expr::col((EntitySearch::Table, EntitySearch::EntityTypeNameKeys)),
            entity_type.get(),
        ))
        .take();
    Query::select().expr(scalar_subquery(counted).sub(scalar_subquery(expired))).take()
}

/// The dictionary keys of types of which every Entity `query` selects
/// carries one: the covering types of each selector's type selection
/// ([`TypeSelection::covering_types`]), each once. `None` when a selector
/// names no type or the wildcard, which admit an Entity of any type. A type
/// the dictionary never recorded has no Entity and is left out, so a
/// selection of such types alone yields no key.
///
/// [`TypeSelection::covering_types`]: andromeda_ngsi_ld_query::type_selection::TypeSelection::covering_types
#[must_use]
pub(crate) fn covering_type_keys(query: &CompiledEntityQuery, names: &QueryNames) -> Option<Vec<EntityTypeNameKey>> {
    let selectors = &query.selection.selectors;
    if selectors.is_empty() {
        return None;
    }
    let covering = selectors
        .iter()
        .map(|selector| selector.type_selection.as_ref().and_then(TypeSelection::covering_types))
        .collect::<Option<Vec<_>>>()?;
    let mut keys: Vec<EntityTypeNameKey> = Vec::new();
    for key in covering
        .into_iter()
        .flatten()
        .filter_map(|entity_type| names.types.get_str(entity_type.as_str()))
    {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Some(keys)
}

/// The Entities the census counts of the types keyed `entity_types`, summed,
/// in the branch `schema` (`None` for the live branch):
///
/// ```sql
/// SELECT COALESCE(SUM(entity_delta)::bigint, 0) FROM entity_type_census
///  WHERE entity_type_name_key IN (k1, k2, ...)
/// ```
///
/// No fewer than the Entities of those types that stand: an expired Entity
/// keeps its count until the expiry sweep deletes it, and an Entity of two of
/// the types counts once for each.
#[must_use]
pub(crate) fn census_count(entity_types: &[EntityTypeNameKey], schema: Option<&DynIden>) -> SelectStatement {
    census_sum(
        schema,
        Expr::col(EntityTypeCensus::EntityTypeNameKey).is_in(entity_types.iter().copied().map(type_key)),
    )
}

/// The census ledger of the branch `schema` summed over the rows `keyed`
/// selects, zero when it selects none.
fn census_sum(schema: Option<&DynIden>, keyed: SimpleExpr) -> SelectStatement {
    Query::select()
        .expr(Func::coalesce([
            cast(Func::sum(Expr::col(EntityTypeCensus::EntityDelta)).into(), PostgresType::Bigint),
            Expr::val(0_i64),
        ]))
        .from(qualified(schema, EntityTypeCensus::Table))
        .and_where(keyed)
        .take()
}

/// The type key `entity_type`, inlined as every type key is, so the planner
/// reads it from the statistics of the census.
fn type_key(entity_type: EntityTypeNameKey) -> SimpleExpr {
    int_literal(i64::from(entity_type.get()))
}

#[cfg(test)]
mod tests {
    use crate::{
        census_total::{census_count, census_total, covering_type_keys},
        geo_page_fixtures::{iri, names, sensors, sensors_and_gateways},
    };
    use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, standing_instant::StandingInstant, type_selection::TypeSelection};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::entity_type_name_key::EntityTypeNameKey;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, DynIden, IntoIden};

    #[test]
    fn a_type_total_is_its_census_count_less_its_expired_entities() {
        assert_statement_snapshot!(
            "census-total-a-type-total-is-its-census-count-less-its-expired-entities",
            census_total(EntityTypeNameKey::from(3), None, StandingInstant::WhenRead)
        );
    }

    #[test]
    fn a_snapshot_branch_counts_from_its_own_census_and_entities() {
        let schema: DynIden = Alias::new("snap_5").into_iden();
        assert_statement_snapshot!(
            "census-total-a-snapshot-branch-counts-from-its-own-census-and-entities",
            census_total(EntityTypeNameKey::from(3), Some(&schema), StandingInstant::WhenRead)
        );
    }

    #[test]
    fn the_census_count_of_several_types_sums_their_ledgers() {
        assert_statement_snapshot!(
            "census-total-the-census-count-of-several-types-sums-their-ledgers",
            census_count(&[EntityTypeNameKey::from(3), EntityTypeNameKey::from(4)], None)
        );
    }

    /// Every Entity of `Sensor|Gateway` carries one of the two; a selector
    /// naming no type admits every type; `Beacon` was never recorded.
    #[test]
    fn the_covering_type_keys_bound_a_selection_by_type_alone() {
        let keys = |selectors: Vec<EntityConstraint<_>>| {
            let mut query = sensors();
            query.selection.selectors = selectors;
            covering_type_keys(&query, &names())
        };
        let typed = |name: &str| {
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri(name).into())))
                .build()
        };
        assert_eq!(covering_type_keys(&sensors(), &names()), Some(vec![EntityTypeNameKey::from(3)]));
        assert_eq!(
            covering_type_keys(&sensors_and_gateways(), &names()),
            Some(vec![EntityTypeNameKey::from(3), EntityTypeNameKey::from(4)])
        );
        assert_eq!(
            keys(vec![typed("Sensor"), typed("Gateway"), typed("Sensor")]),
            Some(vec![EntityTypeNameKey::from(3), EntityTypeNameKey::from(4)])
        );
        assert_eq!(keys(vec![typed("Sensor"), EntityConstraint::builder().build()]), None);
        assert_eq!(keys(vec![typed("Beacon")]), Some(Vec::new()));
        assert_eq!(keys(Vec::new()), None);
    }
}
