//! How a read in value order names the ordered Attribute: by its dictionary
//! key written into the statement, never bound.
//!
//! A keyed page walked in value order keeps one generic plan per connection,
//! and a generic plan sees a bound key as an unknown value. Each read in value
//! order rests on the Attribute's statistics: the kinded probes of the
//! occupied columns on how few of its instances hold a kind, and the read of
//! its carriers on how many it has, to walk its value index rather than sort
//! the selection's instances. Written as a literal, as the selection's types
//! are, the key reaches the planner under a generic plan as under a custom
//! one. The key is minted by the dictionary, never taken from the request.

use andromeda_postgresql_query::q_predicate::projection_probe::projection_column;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{ExprTrait, SimpleExpr};

/// The key of `attribute`, written into the statement.
pub(crate) fn literal_key(attribute: AttributeNameKey) -> SimpleExpr {
    int_literal(i64::from(attribute.get()))
}

/// An instance of `attribute` among the rows read as `ca`, its key written
/// into the statement.
pub(crate) fn instance_of(attribute: AttributeNameKey) -> SimpleExpr {
    projection_column(CurrentAttributes::AttributeNameKey).eq(literal_key(attribute))
}

#[cfg(test)]
mod tests {
    use crate::ordered_attribute::instance_of;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
    use sea_query::Query;

    #[test]
    fn the_ordered_attribute_is_named_by_its_key_written_into_the_statement() {
        assert_statement_snapshot!(
            "ordered-attribute-the-ordered-attribute-is-named-by-its-key-written-into-the-statement",
            Query::select().expr(instance_of(AttributeNameKey::from(7))).take()
        );
    }
}
