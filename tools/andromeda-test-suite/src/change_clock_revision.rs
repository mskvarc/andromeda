//! The revision a tenant database's context source change clock stands at, read with one session connected straight
//! to the broker's server with its administrative login. Every registration write and every context source
//! subscription write the tenant commits advances it once, so the revision tells a test how many such writes committed.

use crate::{
    config::{BrokerRole, SuiteConfig},
    config_error::ConfigError,
    database_name::DatabaseName,
};
use andromeda_postgresql_schema::context_source_change_clock::ContextSourceChangeClock;
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::{Query, SelectStatement};
use sqlx::{Connection, PgConnection};

/// Why the revision could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ChangeClockReadError {
    /// The stack names no server for the broker.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The tenant database could not be reached, or the read failed.
    #[error("the change clock of the tenant database could not be read")]
    Server(#[from] sqlx::Error),
}

/// The read of the revision of the clock's one row.
fn revision_select() -> SelectStatement {
    Query::select()
        .column(ContextSourceChangeClock::Revision)
        .from(ContextSourceChangeClock::Table)
        .to_owned()
}

/// The revision the change clock of `database`, on the server of the broker of `role`, stands at.
///
/// # Errors
///
/// Returns [`ChangeClockReadError`] when the stack names no such server, or the session cannot connect or read the
/// clock.
pub async fn change_clock_revision(role: BrokerRole, database: &DatabaseName) -> Result<i64, ChangeClockReadError> {
    let url = SuiteConfig::get().map_err(Clone::clone)?.servers().database(role, database)?;
    let mut connection = PgConnection::connect(url.as_str()).await?;
    let revision = revision_select().to_query_scalar::<i64>().fetch_one(&mut connection).await?;
    connection.close().await?;
    Ok(revision)
}

#[cfg(test)]
mod tests {
    use crate::change_clock_revision::revision_select;
    use googletest::prelude::*;
    use sea_query::PostgresQueryBuilder;

    #[gtest]
    fn the_read_selects_the_revision_of_the_change_clock() -> Result<()> {
        verify_that!(
            revision_select().to_string(PostgresQueryBuilder),
            eq(r#"SELECT "revision" FROM "context_source_change_clock""#)
        )
    }
}
