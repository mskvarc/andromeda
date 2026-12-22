//! Damaging the stored history of a tenant database, so that an instance no longer reads back: an administrative session
//! connected straight to the broker's server gives the instances holding one number a unit code no unit has.

use crate::{broker_role::BrokerRole, config::SuiteConfig, config_error::ConfigError, database_name::DatabaseName};
use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::{Expr, ExprTrait, Query, UpdateStatement};
use sqlx::{Connection, PgConnection};

/// A stored unit code that names no unit.
const UNKNOWN_UNIT_CODE: i16 = 32_000;

/// Why the history could not be damaged.
#[derive(Debug, thiserror::Error)]
pub enum HistoryDamageError {
    /// The stack names no server for the broker.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The tenant database could not be reached, or the update failed.
    #[error("the history of the tenant database could not be damaged")]
    Server(#[from] sqlx::Error),
    /// No stored instance holds the number, so nothing was damaged.
    #[error("no stored instance holds the number {0}")]
    NoInstance(i32),
}

/// The update giving every instance holding `number` a unit code no unit has.
fn damaging_update(number: i32) -> UpdateStatement {
    Query::update()
        .table(AttributeHistory::Table)
        .value(AttributeHistory::UnitCodeId, UNKNOWN_UNIT_CODE)
        .and_where(Expr::col(AttributeHistory::ValueNumber).eq(number))
        .to_owned()
}

/// Leaves every history instance of `database`, on the server of the broker of `role`, that holds `number` unreadable.
///
/// # Errors
///
/// Returns [`HistoryDamageError`] when the stack names no such server, the session cannot connect or update, or no
/// instance holds `number`.
pub async fn damage_instances_holding(role: BrokerRole, database: &DatabaseName, number: i32) -> Result<(), HistoryDamageError> {
    let url = SuiteConfig::get().map_err(Clone::clone)?.servers().database(role, database)?;
    let mut connection = PgConnection::connect(url.as_str()).await?;
    let damaged = damaging_update(number).to_query().execute(&mut connection).await?.rows_affected();
    connection.close().await?;
    if damaged == 0 { Err(HistoryDamageError::NoInstance(number)) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use crate::damaged_history::damaging_update;
    use googletest::prelude::*;
    use sea_query::PostgresQueryBuilder;

    #[gtest]
    fn the_update_reaches_the_instances_holding_the_number() -> Result<()> {
        verify_that!(
            damaging_update(21).to_string(PostgresQueryBuilder),
            eq(r#"UPDATE "attribute_history" SET "unit_code_id" = 32000 WHERE "value_number" = 21"#)
        )
    }
}
