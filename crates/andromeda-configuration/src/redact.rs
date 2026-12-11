//! The effective configuration with its secrets hidden, for operator output.

use crate::{broker_config::BrokerConfig, schema::database::connection::PostgresConnection};
use sonic_rs::Error as JsonError;
use thiserror::Error;
use toml::ser::Error as TomlError;
use url_macro::url;

/// What a database connection is replaced with: it names no host and carries
/// no credential.
fn redacted_connection() -> PostgresConnection {
    PostgresConnection::new(url!("postgres://redacted.invalid/redacted"))
}

/// The effective configuration could not be written out.
#[derive(Debug, Error)]
pub enum RenderError {
    /// Writing JSON failed.
    #[error("the effective configuration could not be written as JSON")]
    Json(#[from] JsonError),
    /// Writing TOML failed.
    #[error("failed to serialize effective configuration as TOML: {0}")]
    Toml(#[from] TomlError),
}

/// The dotted paths of the keys [`redacted`] replaces. The configuration
/// descriptor marks exactly these sensitive.
pub const SENSITIVE_KEYS: [&str; 2] = ["database.connection", "database.pooler.connection"];

/// The configuration with both database connections, the direct one and the
/// pooler's, replaced, since either may carry a password.
#[must_use]
pub fn redacted(config: &BrokerConfig) -> BrokerConfig {
    // clone: the output is a printable copy; the live configuration is not changed.
    let mut redacted = config.clone();
    redacted.database.connection = redacted_connection();
    if let Some(pooler) = &mut redacted.database.pooler {
        pooler.connection = redacted_connection();
    }
    redacted
}

/// The redacted configuration as pretty JSON.
///
/// # Errors
///
/// Returns [`RenderError::Json`] when writing fails.
pub fn redacted_json(config: &BrokerConfig) -> Result<String, RenderError> {
    Ok(sonic_rs::to_string_pretty(&redacted(config))?)
}

/// The redacted configuration as pretty TOML.
///
/// # Errors
///
/// Returns [`RenderError::Toml`] when writing fails.
pub fn redacted_toml(config: &BrokerConfig) -> Result<String, RenderError> {
    Ok(toml::to_string_pretty(&redacted(config))?)
}

#[cfg(test)]
mod tests {
    use crate::{
        broker_config::BrokerConfig,
        redact::{SENSITIVE_KEYS, redacted},
        schema::database::{connection::PostgresConnection, pooler::PoolerConfig},
    };
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, ValueRef};
    use std::{collections::BTreeSet, num::NonZeroU32};
    use url_macro::url;

    /// The dotted path of every leaf of `value` with its value.
    fn leaves(value: &Value, path: &str, into: &mut Vec<(String, Value)>) {
        match value.as_ref() {
            ValueRef::Object(members) => members
                .iter()
                .for_each(|(name, member)| leaves(member, &if path.is_empty() { name.to_owned() } else { format!("{path}.{name}") }, into)),
            ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) | ValueRef::Array(_) => into.push((path.to_owned(), value.clone())),
        }
    }

    #[test]
    fn redaction_changes_exactly_the_sensitive_keys() -> Result<(), sonic_rs::Error> {
        let mut config = BrokerConfig::new(PostgresConnection::new(url!("postgres://user:secret@db.example/andromeda")));
        config.database.pooler = Some(PoolerConfig {
            connection: PostgresConnection::new(url!("postgres://user:secret@pooler.example/andromeda")),
            max_connections_per_tenant: NonZeroU32::MIN,
        });
        let (mut before, mut after) = (Vec::new(), Vec::new());
        leaves(&sonic_rs::to_value(&config)?, "", &mut before);
        leaves(&sonic_rs::to_value(&redacted(&config))?, "", &mut after);
        let changed: BTreeSet<&str> = before
            .iter()
            .zip(&after)
            .filter(|(before, after)| before != after)
            .map(|(before, _)| before.0.as_str())
            .collect();
        assert_eq!(changed, SENSITIVE_KEYS.into_iter().collect::<BTreeSet<_>>());
        Ok(())
    }
}
