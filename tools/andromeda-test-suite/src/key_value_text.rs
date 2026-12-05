//! Key-value pairs written as JSON text, each value under a term of the request's `@context` where the client model
//! writes it under its core term `value` only (Table 5.2.22-1).

use ngsi_ld::model::{InvalidJson, KeyValuePair, RawJson};
use std::collections::BTreeMap;

/// Why the pairs could not be written as JSON text.
#[derive(Debug, thiserror::Error)]
pub enum KeyValueTextError {
    /// A pair could not be serialized.
    #[error("the pairs could not be written as JSON")]
    Written(#[from] serde_json::Error),
    /// The written pairs do not read back as JSON.
    #[error("the written pairs are no JSON text")]
    Json(#[from] InvalidJson),
}

/// `pairs` written as one JSON array, each pair an object of its `key` and of its value under `term`.
///
/// # Errors
///
/// Returns [`KeyValueTextError`] when the pairs cannot be written or read back as JSON, which strings always can.
pub fn pairs_with_values_under(term: &str, pairs: &[KeyValuePair]) -> Result<RawJson, KeyValueTextError> {
    let written = pairs
        .iter()
        .map(|pair| BTreeMap::from([("key", pair.key()), (term, pair.value())]))
        .collect::<Vec<_>>();
    Ok(serde_json::to_string(&written)?.parse()?)
}
