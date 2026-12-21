//! The datatypes the stored values declare, and the scalar columns a row
//! holds them in.

use crate::fixtures::{current_state::intern_type, statements::name, test_error::UpgradeTestError};
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, statement::Statement};
use sea_query::{Expr, ExprTrait, Order, Query};
use sqlx::PgPool;

/// `xsd:integer`.
pub(crate) const INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

/// `xsd:decimal`.
pub(crate) const DECIMAL: &str = "http://www.w3.org/2001/XMLSchema#decimal";

/// `xsd:double`.
pub(crate) const DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";

/// `xsd:positiveInteger`, whose values start at 1.
pub(crate) const POSITIVE_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#positiveInteger";

/// `xsd:unsignedByte`, whose values run from 0 to 255.
pub(crate) const UNSIGNED_BYTE: &str = "http://www.w3.org/2001/XMLSchema#unsignedByte";

/// `xsd:boolean`.
pub(crate) const BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";

/// `xsd:string`.
pub(crate) const STRING: &str = "http://www.w3.org/2001/XMLSchema#string";

/// A `valueType` the broker does not recognise, as annex C's `Integer`
/// expands.
pub(crate) const COUNT: &str = "https://uri.etsi.org/ngsi-ld/default-context/Count";

/// The `entity_type_names` keys of the datatypes the stored values declare.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DatatypeKeys {
    /// [`INTEGER`].
    pub(crate) integer: i32,
    /// [`DECIMAL`].
    pub(crate) decimal: i32,
    /// [`DOUBLE`].
    pub(crate) double: i32,
    /// [`POSITIVE_INTEGER`].
    pub(crate) positive_integer: i32,
    /// [`UNSIGNED_BYTE`].
    pub(crate) unsigned_byte: i32,
    /// [`BOOLEAN`].
    pub(crate) boolean: i32,
    /// [`STRING`].
    pub(crate) string: i32,
    /// [`COUNT`].
    pub(crate) count: i32,
}

/// Adds every datatype the stored values declare to the dictionary.
pub(crate) async fn intern_datatypes(pool: &PgPool) -> Result<DatatypeKeys, UpgradeTestError> {
    Ok(DatatypeKeys {
        integer: intern_type(pool, INTEGER).await?,
        decimal: intern_type(pool, DECIMAL).await?,
        double: intern_type(pool, DOUBLE).await?,
        positive_integer: intern_type(pool, POSITIVE_INTEGER).await?,
        unsigned_byte: intern_type(pool, UNSIGNED_BYTE).await?,
        boolean: intern_type(pool, BOOLEAN).await?,
        string: intern_type(pool, STRING).await?,
        count: intern_type(pool, COUNT).await?,
    })
}

/// The scalar columns of one row: its value kind, its number as `numeric`
/// text, its text and its Boolean.
pub(crate) type HeldColumns = (i16, Option<String>, Option<String>, Option<bool>);

/// The scalar columns of the rows of `table` whose `key_column` is `key`, in
/// `order_by` order.
pub(crate) async fn held_columns(pool: &PgPool, table: &str, key_column: &str, key: i64, order_by: &str) -> Result<Vec<HeldColumns>, UpgradeTestError> {
    let select = Query::select()
        .column(name("value_kind"))
        .expr(cast(Expr::col(name("value_number")), PostgresType::Text))
        .column(name("value_string"))
        .column(name("value_boolean"))
        .from(name(table))
        .and_where(Expr::col(name(key_column)).eq(key))
        .order_by(name(order_by), Order::Asc)
        .to_owned();
    Ok(select.to_query_as().fetch_all(pool).await?)
}
