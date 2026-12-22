//! The datatype that tells one attribute history row's value from the same JSON
//! value declared as none.
//!
//! A row holds the datatype its value declares in two columns: the `@type` of
//! the literal and the `valueType` of its attribute, which clause 4.5.2 makes
//! "a non-reified alternative to the use of a native JSON-LD @type". They
//! declare one datatype between them, so a value typed either way is the same
//! value. RDF 1.1 Concepts section 3.3 makes the datatype IRI part of the
//! literal, so it stands apart from the untyped value, unless it is a datatype
//! the JSON value has without declaring it ([`implied_datatypes`]).

use andromeda_ngsi_ld_lexicon::datatype::implied_datatype::implied_datatypes;
use andromeda_postgresql_query::declared_operand::deciding_datatype;
use andromeda_postgresql_schema::{name_dictionary::EntityTypeNames, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::literal::{int_literal, text_literal};
use andromeda_postgresql_stored_values::attribute_kind::AttributeKind;
use sea_query::{CaseStatement, DynIden, Expr, ExprTrait, Iden, IntoIden, Query, QueryStatementBuilder, SelectStatement, SimpleExpr};

/// The families whose `valueType` declares the datatype of the value they
/// hold, or of each item of it.
///
/// The value of every other family is typed by the family: a geometry, a
/// target, a term, a `languageMap` or JSON, which a `valueType` restates.
const DATATYPED_FAMILIES: [AttributeKind; 2] = [AttributeKind::Property, AttributeKind::ListProperty];

/// Alias `named`: the datatypes a row declares, by name.
#[derive(Iden, Clone, Copy)]
#[iden = "named"]
struct Named;

/// Alias `declared`: the one datatype the two declarations of a row decide.
#[derive(Iden, Clone, Copy)]
#[iden = "declared"]
struct Declared;

/// Column `own`: the datatype of the literal itself.
#[derive(Iden, Clone, Copy)]
#[iden = "own"]
struct Own;

/// Column `value_type`: the `valueType` of the attribute.
#[derive(Iden, Clone, Copy)]
#[iden = "value_type"]
struct ValueType;

/// Column `datatype`: the datatype the two decide.
#[derive(Iden, Clone, Copy)]
#[iden = "datatype"]
struct Datatype;

/// The IRI of the datatype that makes the value of the attribute history row
/// under `row` another value than the same JSON value declaring none; SQL
/// `NULL` when it declares none, or one that adds nothing to it.
///
/// The dictionary is read only for a row that declares a datatype.
#[must_use]
pub(crate) fn distinguishing_datatype(row: impl IntoIden) -> SimpleExpr {
    let row: DynIden = row.into_iden();
    let column = |column: AttributeHistory| Expr::col((row.clone(), column));
    let of_a_datatyped_family = column(AttributeHistory::AttributeKind).is_in(DATATYPED_FAMILIES.map(|family| int_literal(i64::from(family.code()))));
    let declares_a_datatype = column(AttributeHistory::ValueDatatypeKey)
        .is_not_null()
        .or(column(AttributeHistory::ValueTypeKey).is_not_null());
    let mut named = Query::select();
    named
        .expr_as(name_of(column(AttributeHistory::ValueDatatypeKey)), Own)
        .expr_as(name_of(column(AttributeHistory::ValueTypeKey)), ValueType);
    let mut declared = Query::select();
    declared
        .expr_as(deciding_datatype(Expr::col((Named, Own)), Expr::col((Named, ValueType))), Datatype)
        .from_subquery(named, Named);
    let mut distinguishing = Query::select();
    distinguishing
        .column((Declared, Datatype))
        .from_subquery(declared, Declared)
        .and_where(Expr::col((Declared, Datatype)).is_not_in(implied_datatypes().map(|iri| text_literal(iri.as_str()))));
    CaseStatement::new()
        .case(of_a_datatyped_family.and(declares_a_datatype), scalar(distinguishing))
        .into()
}

/// The IRI the type dictionary holds under `key`.
fn name_of(key: SimpleExpr) -> SimpleExpr {
    let mut name = Query::select();
    name.column((EntityTypeNames::Table, EntityTypeNames::Name))
        .from(EntityTypeNames::Table)
        .and_where(Expr::col((EntityTypeNames::Table, EntityTypeNames::EntityTypeNameKey)).eq(key));
    scalar(name)
}

/// `select` read as the one value it answers.
fn scalar(select: SelectStatement) -> SimpleExpr {
    SimpleExpr::SubQuery(None, Box::new(select.into_sub_query_statement()))
}

#[cfg(test)]
mod tests {
    use crate::declared_datatype::distinguishing_datatype;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Query};

    /// The two declarations are read as the one datatype they decide, and a
    /// datatype the JSON value has without declaring it is left out.
    #[test]
    fn the_datatype_a_row_declares_is_read_by_name_unless_the_value_implies_it() {
        let statement = Query::select().expr(distinguishing_datatype(Alias::new("ah"))).to_owned();
        assert_statement_snapshot!(
            "declared-datatype-the-datatype-a-row-declares-is-read-by-name-unless-the-value-implies-it",
            statement
        );
    }
}
