//! An Attribute's instances named by keys written into the statement, never
//! bound: the Attribute's dictionary key, and the value kind an instance
//! holds.
//!
//! A statement planned once per connection, or run on a cached plan, sees a
//! bound key as an unknown value. Two kinds of read rest on the Attribute's
//! statistics. A read in value order does: the kinded probes of its occupied
//! columns on how few of its instances hold a kind, and the read of its
//! carriers on how many it has, to walk its value index rather than sort the
//! selection's instances. So does the guard a count reads beside a walk that
//! leaves out the JSON literal readings, which probes each Attribute for an
//! instance holding a JSON literal. A plain `EXISTS` is planned for its first
//! row from estimates the planner takes as independent, and where literals are
//! common under another Attribute it would read the whole relation for an
//! Attribute that holds none.
//!
//! Written as a literal, as the selection's types are, the key reaches the
//! planner under a generic plan as under a custom one, and beside a value kind
//! written the same way the pair reaches the statistics kept on the two
//! columns together. The key is minted by the dictionary, never taken from the
//! request.

use crate::q_predicate::projection_probe::projection_column;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, value_kind::ValueKind};
use sea_query::{ExprTrait, SimpleExpr};

/// The key of `attribute`, written into the statement.
#[must_use]
pub fn literal_key(attribute: AttributeNameKey) -> SimpleExpr {
    int_literal(i64::from(attribute.get()))
}

/// An instance of `attribute` among the rows read as `ca`, its key written
/// into the statement.
#[must_use]
pub fn instance_of(attribute: AttributeNameKey) -> SimpleExpr {
    projection_column(CurrentAttributes::AttributeNameKey).eq(literal_key(attribute))
}

/// An instance holding a value of `kind` among the rows read as `ca`, the
/// kind written into the statement.
#[must_use]
pub fn holding_kind(kind: ValueKind) -> SimpleExpr {
    projection_column(CurrentAttributes::ValueKind).eq(int_literal(i64::from(kind.code())))
}

#[cfg(test)]
mod tests {
    use crate::written_instance_keys::{holding_kind, instance_of};
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, value_kind::ValueKind};
    use sea_query::{ExprTrait, Query};

    #[test]
    fn the_attribute_is_named_by_its_key_written_into_the_statement() {
        assert_statement_snapshot!(
            "written-instance-keys-the-attribute-is-named-by-its-key-written-into-the-statement",
            Query::select().expr(instance_of(AttributeNameKey::from(7))).take()
        );
    }

    #[test]
    fn the_value_kind_is_written_into_the_statement_beside_the_key() {
        assert_statement_snapshot!(
            "written-instance-keys-the-value-kind-is-written-into-the-statement-beside-the-key",
            Query::select()
                .expr(instance_of(AttributeNameKey::from(7)).and(holding_kind(ValueKind::Object)))
                .take()
        );
    }
}
