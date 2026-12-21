//! The keys a table of the statement's sources gives, read for a gate that
//! names each missing or unknown key under the item or table it is in.
//!
//! The template prints what the tables hold and checks none of it, so a key
//! it reads that is missing would stop the build of a release, and a key it
//! does not read, such as a misspelt one, would drop what it holds from the
//! statement unseen.

use toml_edit::{Item, TableLike};

/// Record in `violations`, under `subject`, each of `keys` that `table` does
/// not give as text.
pub(crate) fn missing_text(table: &dyn TableLike, subject: &str, keys: &[&str], violations: &mut Vec<String>) {
    for key in keys {
        if table.get(key).and_then(Item::as_str).is_none() {
            violations.push(format!("{subject}: gives no {key}"));
        }
    }
}

/// Record in `violations`, under `subject`, that `table` holds a key `keys`
/// does not list.
pub(crate) fn unknown_keys(table: &dyn TableLike, subject: &str, keys: &[&str], violations: &mut Vec<String>) {
    if table.iter().any(|(key, _)| !keys.contains(&key)) {
        violations.push(format!("{subject}: holds a key other than {}", keys.join(", ")));
    }
}
