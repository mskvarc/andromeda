//! The Entities of a selection in the order of one Attribute's value index
//! (clause 4.23).
//!
//! The plain page reads each Entity's ordered value through a lateral and
//! sorts the selection on keys computed from it: the clause 4.23.2 rank of the
//! value's datatype, then the value as each datatype compares. No index orders
//! those keys, so any read in that order sorts the whole selection first. When
//! every instance of the Attribute holds a number, every Entity carrying it
//! ranks as a Number and compares on `value_number`; when every instance holds
//! a `DateTime`, every carrier ranks as a `DateTime` and compares on the
//! instant in `value_date_time` (clause 4.23.1). The Attribute's value index
//! holds either in order, so its carriers are read in the page's order: each
//! instance kept when it is its Entity's first standing instance in written
//! order, ties broken by identifier, the read gated on its column holding every
//! instance.
//!
//! Which columns the instances occupy is read once per statement into
//! [`OccupiedColumns`] when the statement runs, so an ordering is accepted
//! whatever kind its Attribute holds: a String or a mix of kinds shuts both
//! gates, and the read returns nothing. Every read projects the plain page's
//! sort columns, the value's [`ranked_keys`] and then the
//! [`identifier_tiebreak`], so whichever branch of a page answers restates one
//! order. Clause 4.23.2 ranks an Entity without the Attribute after every
//! value, so those are read with every value key null, in identifier order.
//!
//! Every read names the Attribute by its key written into the statement
//! ([`instance_of`]), so a generic plan prices it with the Attribute's
//! statistics. Within one column's read the rank and the other values are
//! constants, so a walk that probes the carriers orders them by the column's
//! value and the identifier alone ([`varying_keys`]). A read in value order
//! probes each instance it visits for its Entity's earlier instances, where
//! the plain page reads each selected Entity once, so each page bounds how far
//! it reads in value order.

use crate::{
    entity_page::{PageTotal, ProjectedPage, projected_page},
    entity_relations::EntityRelations,
    gated_page::PageSource,
    occupied_columns::{OccupiedColumns, held_alone, occupied_columns},
    walked_column::WalkedColumn,
};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    ordering::{expanded_ordering_target::ExpandedOrderingTarget, sort_direction::SortDirection},
};
use andromeda_postgresql_query::{
    entity_ordering::ordering_collation,
    entity_row_refs::EntityRowRefs,
    one_time_gate::materialized,
    ordering::result_ordering::{RankedValue, identifier_tiebreak, ranked_keys},
    q_predicate::projection_probe::{Ca, projection_column, standing},
    query_names::QueryNames,
    sort_key::{KeyOrder, SortKey},
    standing_instant::instant_of,
    written_instance_keys::{instance_of, literal_key},
};
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::{
    cast::typed_null,
    collation::{PostgresCollation, collate},
    literal::int_literal,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_form::expiry::unexpired;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, CommonTableExpression, Condition, Expr, ExprTrait, Iden, JoinType, Query, SelectStatement};

/// The name an instance of the same Entity's Attribute written before the
/// carrier is read under.
#[derive(Iden, Clone, Copy)]
#[iden = "earlier"]
struct Earlier;

/// An ordering the value index of its Attribute can serve: one term on the
/// own value of an Attribute the dictionary has recorded.
pub(crate) struct ValueOrder {
    /// The ordered Attribute.
    attribute: AttributeNameKey,
    /// The direction the term runs in.
    direction: SortDirection,
    /// The collation the term compares text under, which the plain page's
    /// text key carries and every read's must match.
    collation: PostgresCollation,
}

impl ValueOrder {
    /// The value order of `query`'s ordering: one term, on the own value of an
    /// Attribute the dictionary has recorded, measuring no distance. `None`
    /// for several terms, a sub-attribute path, a distance, an Attribute the
    /// dictionary never recorded, and an ordering by the identifier, the type,
    /// the Scope or a system attribute.
    pub(crate) fn of(query: &CompiledEntityQuery, names: &QueryNames) -> Option<ValueOrder> {
        let [term] = query.ordering.terms.as_slice() else {
            return None;
        };
        let path = match &term.target {
            ExpandedOrderingTarget::Attribute(path) => path,
            ExpandedOrderingTarget::Id
            | ExpandedOrderingTarget::Type
            | ExpandedOrderingTarget::Scope
            | ExpandedOrderingTarget::CreatedAt
            | ExpandedOrderingTarget::ModifiedAt => return None,
        };
        if !path.is_simple() || term.direction.is_distance() {
            return None;
        }
        Some(ValueOrder {
            attribute: names.attributes.get_str(path.attribute.as_str())?,
            direction: SortDirection::from(term.direction),
            collation: ordering_collation(term.collation.as_ref()),
        })
    }

    /// `occupied_columns AS MATERIALIZED (...)`: which value columns the
    /// instances of the Attribute occupy, in the branch of `rows`, read once
    /// for every gate of the statement on a column holding every instance.
    pub(crate) fn occupied(&self, rows: &EntityRowRefs) -> CommonTableExpression {
        materialized(occupied_columns(rows, self.attribute), OccupiedColumns)
    }

    /// The first `limit` carriers of the Attribute in `column`, past the first
    /// `offset` when it names a number, among the Entities `relations` read
    /// under `condition`, in the term's order, projected under the plain
    /// page's sort columns.
    ///
    /// The read is gated on `column` holding every instance of the Attribute,
    /// the one case in which the column's index yields the plain page's order,
    /// so it reads nothing otherwise. Each carrier is its Entity's first
    /// standing instance in written order, the one the Entity orders by.
    pub(crate) fn carriers(
        &self,
        source: &PageSource<'_>,
        column: WalkedColumn,
        relations: EntityRelations,
        condition: Condition,
        limit: u64,
        offset: Option<u64>,
    ) -> ProjectedPage {
        let rows = source.rows;
        let mut page = Query::select();
        relations.apply_from(&mut page, source.schema, rows.standing());
        page.join(
            JoinType::InnerJoin,
            rows.table(CurrentAttributes::Table).alias(Ca),
            projection_column(CurrentAttributes::EntityKey).eq(rows.entity_key_column()),
        )
        .cond_where(
            condition
                .add(held_alone(column.held()))
                .add(instance_of(self.attribute))
                .add(projection_column(column.held().column()).is_not_null())
                .add(standing(rows))
                .add(Expr::exists(earlier_instance(rows, self.attribute)).not()),
        )
        .limit(limit);
        if let Some(offset) = offset {
            page.offset(offset);
        }
        let value = column.ranked_value(self.direction, &self.collation);
        projected_page(page, rows, self.keys(value, rows), PageTotal::Omitted)
    }

    /// The first `need` Entities of the selection `source` reads that
    /// `condition` keeps and that carry no standing instance of the
    /// Attribute, in identifier order, projected under the plain page's sort
    /// columns with no value, which clause 4.23.2 ranks last.
    pub(crate) fn without_attribute(&self, source: &PageSource<'_>, condition: Condition, need: u64) -> SelectStatement {
        let rows = source.rows;
        let mut carried = Query::select();
        carried
            .expr(int_literal(1))
            .from(rows.table(CurrentAttributes::Table).alias(Ca))
            .and_where(projection_column(CurrentAttributes::EntityKey).eq(rows.entity_key_column()))
            .and_where(instance_of(self.attribute))
            .and_where(standing(rows));
        let mut page = Query::select();
        source.relations.clone().apply_from(&mut page, source.schema, rows.standing());
        page.cond_where(condition.add(Expr::exists(carried.take()).not())).limit(need);
        let value = RankedValue {
            rank: typed_null(PostgresType::Integer),
            number: typed_null(PostgresType::Numeric),
            instant: typed_null(PostgresType::Timestamptz),
            text: collate(typed_null(PostgresType::Text), &self.collation),
        };
        projected_page(page, rows, self.keys(value, rows), PageTotal::Omitted).select
    }

    /// The keys a read orders `value` by: the term's four, then the
    /// identifier.
    fn keys(&self, value: RankedValue, rows: &EntityRowRefs) -> Vec<SortKey> {
        ranked_keys(value, self.direction).into_iter().chain([identifier_tiebreak(rows)]).collect()
    }
}

/// The columns of `order`, the sort columns of a read of the carriers in
/// `column`, by which those carriers differ: the column's value and then the
/// identifier, each in the direction the term gives it.
///
/// [`ranked_keys`] orders a value by its rank, its number, its instant and its
/// text, and [`ValueOrder::keys`] the identifier after them. Among the
/// carriers of one column the rank and the other two values are the same
/// constant for every row, so these two columns order them as all five do.
/// Any other layout is returned whole, which orders them the same way.
pub(crate) fn varying_keys(column: WalkedColumn, order: &[(Alias, KeyOrder)]) -> Vec<&(Alias, KeyOrder)> {
    match (column, order) {
        (WalkedColumn::Number, [_, number, _, _, identifier]) => vec![number, identifier],
        (WalkedColumn::DateTime, [_, _, instant, _, identifier]) => vec![instant, identifier],
        (WalkedColumn::Number | WalkedColumn::DateTime, every) => every.iter().collect(),
    }
}

/// A standing instance of the carrier's Entity's Attribute written before it:
/// the ordered value is the first standing instance's in written order.
fn earlier_instance(rows: &EntityRowRefs, attribute: AttributeNameKey) -> SelectStatement {
    let column = |column: CurrentAttributes| Expr::col((Earlier, column));
    Query::select()
        .expr(int_literal(1))
        .from(rows.table(CurrentAttributes::Table).alias(Earlier))
        .and_where(column(CurrentAttributes::EntityKey).eq(projection_column(CurrentAttributes::EntityKey)))
        .and_where(column(CurrentAttributes::AttributeNameKey).eq(literal_key(attribute)))
        .and_where(unexpired(column(CurrentAttributes::ExpiresAt), instant_of(rows.standing())))
        .and_where(column(CurrentAttributes::Ordinal).lt(projection_column(CurrentAttributes::Ordinal)))
        .take()
}

#[cfg(test)]
mod tests {
    use crate::{
        entity_page::sort_column,
        geo_page_fixtures::{ordering_term, own_value},
        value_order::{ValueOrder, varying_keys},
        walked_column::WalkedColumn,
    };
    use andromeda_ngsi_ld_query::{
        entity::compiled::CompiledEntityQuery,
        entity_selection::EntitySelection,
        ordering::{ordering_direction::OrderingDirection, sort_direction::SortDirection},
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
    use andromeda_postgresql_query::{
        query_names::QueryNames,
        sort_key::{KeyOrder, NullPlacement},
    };
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;
    use sea_query::Alias;

    const SPEED: &str = "https://example.com/speed";

    /// A query ordered ascending by the own value of `attribute`.
    fn ordered_by(attribute: &str) -> CompiledEntityQuery {
        let mut query = CompiledEntityQuery::builder().selection(EntitySelection::builder().build()).build();
        query.ordering.terms = vec![ordering_term(own_value(attribute), OrderingDirection::Asc)];
        query
    }

    /// The dictionary has recorded `speed` at key 7 and `location` at key 9.
    fn names() -> QueryNames {
        QueryNames {
            attributes: ResolvedNames::from_pairs(
                [(SPEED, 7), (LOCATION.as_str(), 9)].map(|(name, key)| (name.parse().expect("valid name"), AttributeNameKey::from(key))),
            ),
            ..QueryNames::default()
        }
    }

    /// No `location` instance occupies a number or date-time column, so the
    /// gates of a walk by its value never open and the plain page answers.
    #[test]
    fn the_default_location_takes_a_value_order_no_gate_opens() {
        assert!(ValueOrder::of(&ordered_by(LOCATION.as_str()), &names()).is_some());
    }

    /// The rank is `sort_0`, the number `sort_1`, the instant `sort_2`, the
    /// text `sort_3` and the identifier `sort_4`: among the carriers of one
    /// column every key but its value's and the identifier is a constant.
    #[test]
    fn a_column_walk_orders_by_the_columns_value_and_the_identifier() {
        let order: Vec<(Alias, KeyOrder)> = (0..5)
            .map(|position| (sort_column(position), KeyOrder::new(SortDirection::Descending, NullPlacement::Unstated)))
            .collect();
        assert_eq!(varying_keys(WalkedColumn::Number, &order), [&order[1], &order[4]]);
        assert_eq!(varying_keys(WalkedColumn::DateTime, &order), [&order[2], &order[4]]);
    }

    /// Any other layout keeps every key, which orders the carriers the same
    /// way.
    #[test]
    fn a_column_walk_over_another_layout_orders_by_every_key() {
        let order = vec![(sort_column(0), KeyOrder::new(SortDirection::Ascending, NullPlacement::Unstated))];
        assert_eq!(varying_keys(WalkedColumn::Number, &order), [&order[0]]);
    }
}
