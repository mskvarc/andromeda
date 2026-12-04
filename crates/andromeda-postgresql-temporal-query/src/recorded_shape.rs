//! The value shape one `attribute_history` row was recorded in, at the grain
//! Tables 4.5.19.1-1, 4.5.19.1-2 and 4.5.19.1-3 distinguish.
//!
//! The stored `value_kind` code names the typed column a row's value sits in,
//! and for the text column the data type it holds: a String, a value declared
//! as a clause 4.6.3 `Date`, or one declared as a `Time`, which the tables
//! give an `avg` the other two do not have. A JSON string declared as an XSD
//! number or `xsd:boolean` is a number or a Boolean, so its own kind records
//! the shape of the JSON number or boolean. One JSONB column holds a JSON
//! Object, a JSON Array and every JSON literal, and the tables give them
//! different methods: `avg`, `min`, `max` and `sum` are defined over the sizes
//! of arrays and are N/A over objects, and a JSON literal has the methods of
//! the JSON it holds. That split is read from the value itself.

use crate::{alias::Ah, structured_json::structured_json};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::{
    cast::cast,
    json_type::{JsonType, jsonb_type_is},
    literal::int_literal,
    pg_type::PostgresType,
};
use andromeda_postgresql_stored_values::{recorded_shape::RecordedShape, value_kind::ValueKind};
use sea_query::{CaseStatement, Expr, ExprTrait, Iden, SimpleExpr};

/// The name this shape is projected under by [`recorded_shape`].
#[derive(Iden, Clone, Copy)]
#[iden = "recorded_shape"]
pub struct RecordedShapeColumn;

/// Whether the row's stored value shape is `kind`.
fn value_kind_is(kind: ValueKind) -> SimpleExpr {
    Expr::col((Ah, AttributeHistory::ValueKind)).eq(int_literal(i64::from(kind.code())))
}

/// Whether the row's stored value shape is one of `kinds`.
fn value_kind_in(kinds: [ValueKind; 2]) -> SimpleExpr {
    Expr::col((Ah, AttributeHistory::ValueKind)).is_in(kinds.map(|kind| int_literal(i64::from(kind.code()))))
}

/// The code of `shape` as a branch of the projection.
///
/// An integer literal is `int4` in PostgreSQL, but the code the decoder reads
/// is the same `smallint` the `value_kind` column it refines is stored as, so
/// each branch is cast rather than leaving the CASE a wider type than the row
/// it describes.
fn shape(shape: RecordedShape) -> SimpleExpr {
    cast(int_literal(i64::from(shape.code())), PostgresType::Smallint)
}

/// The shape of a row whose value sits in the structured column: the JSON type
/// of the value its client wrote.
///
/// Table 4.5.19.1-1 is defined on the JSON native data types, so a JSON literal
/// is classed by the JSON it holds: a number, a string, a Boolean or an array
/// takes the column of its type, and an object or `null` the JSON Object one.
/// Rows of one stream written as a JSON literal and as a plain value of the
/// same JSON type therefore share one shape.
fn structured_shape() -> SimpleExpr {
    let holds = |json_type: JsonType| jsonb_type_is(structured_json(Ah), json_type);
    CaseStatement::new()
        .case(holds(JsonType::Array), shape(RecordedShape::Array))
        .case(holds(JsonType::Number), shape(RecordedShape::Number))
        .case(holds(JsonType::String), shape(RecordedShape::String))
        .case(holds(JsonType::Boolean), shape(RecordedShape::Boolean))
        .finally(shape(RecordedShape::Object))
        .into()
}

/// The refined shape of the `attribute_history` row aliased `ah`.
///
/// The refinements are tested before the shapes they refine, so a structured
/// value is classed by its JSON type before it could be read as an object, and
/// a canonical temporal rendering never reaches the plain-string branch.
///
/// A tombstone row yields SQL NULL: clause 4.5.7 gives a deletion no value at
/// all, so it has no shape, and every statement that projects this excludes
/// tombstone rows rather than asking what shape one has.
#[must_use]
pub fn recorded_shape() -> SimpleExpr {
    CaseStatement::new()
        .case(value_kind_is(ValueKind::Object), structured_shape())
        .case(value_kind_is(ValueKind::Time), shape(RecordedShape::Time))
        .case(value_kind_is(ValueKind::Date), shape(RecordedShape::Date))
        .case(value_kind_is(ValueKind::String), shape(RecordedShape::String))
        .case(value_kind_in([ValueKind::Number, ValueKind::DeclaredNumber]), shape(RecordedShape::Number))
        .case(value_kind_in([ValueKind::Boolean, ValueKind::DeclaredBoolean]), shape(RecordedShape::Boolean))
        .case(value_kind_is(ValueKind::Geometry), shape(RecordedShape::Geometry))
        .case(value_kind_is(ValueKind::DateTime), shape(RecordedShape::DateTime))
        .case(value_kind_is(ValueKind::Uri), shape(RecordedShape::Uri))
        .into()
}

#[cfg(test)]
mod tests {
    use crate::recorded_shape::recorded_shape;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Query, SelectStatement};

    fn rendered() -> SelectStatement {
        Query::select().expr(recorded_shape()).to_owned()
    }

    /// Table 4.5.19.1-1 gives a JSON Array `avg`/`min`/`max`/`sum` over its
    /// sizes and a JSON Object none of them, so the two have to be separated
    /// inside the one JSONB column that holds both.
    #[test]
    fn an_array_is_separated_from_an_object_by_its_json_type() {
        let statement = rendered();
        assert_statement_snapshot!("recorded-shape-an-array-is-separated-from-an-object-by-its-json-type", statement);
    }

    /// Table 4.5.19.1-1 is defined on the JSON native data types, so a JSON
    /// literal holding a number, a string or a Boolean takes the shape of that
    /// JSON, the shape a plain value of it records, and only an object or
    /// `null` is a JSON Object.
    #[test]
    fn a_json_literal_takes_the_shape_of_the_json_it_holds() {
        let statement = rendered();
        assert_statement_snapshot!("recorded-shape-a-json-literal-takes-the-shape-of-the-json-it-holds", statement);
    }

    /// Table 4.5.19.1-2 gives `Time` an `avg` that the `Date` and the JSON
    /// String sharing its text column do not have, so all three are told apart
    /// by the value kind the write recorded, never by the text.
    #[test]
    fn a_time_and_a_date_are_separated_from_a_plain_string_by_their_value_kind() {
        let statement = rendered();
        assert_statement_snapshot!(
            "recorded-shape-a-time-and-a-date-are-separated-from-a-plain-string-by-their-value-kind",
            statement
        );
    }

    /// Clause 4.5.7: a deletion carries no value, so it has no shape either -
    /// the projection has no fallback branch that would give it one.
    /// A declared number or Boolean is a number or a Boolean, so the tables
    /// give it their methods.
    #[test]
    fn a_declared_number_or_boolean_records_the_shape_of_its_data_type() {
        let statement = rendered();
        assert_statement_snapshot!("recorded-shape-a-declared-number-or-boolean-records-the-shape-of-its-data-type", statement);
    }

    #[test]
    fn a_tombstone_row_falls_out_of_the_projection_with_no_shape() {
        let statement = rendered();
        assert_statement_snapshot!("recorded-shape-a-tombstone-row-falls-out-of-the-projection-with-no-shape", statement);
    }

    /// The patterns and the branch codes are rendered inline, so projecting a
    /// shape adds no placeholder and shifts no binding a caller made.
    #[test]
    fn the_projection_binds_no_parameter_of_its_own() {
        let statement = rendered();
        assert_statement_snapshot!("recorded-shape-the-projection-binds-no-parameter-of-its-own", statement);
    }
}
