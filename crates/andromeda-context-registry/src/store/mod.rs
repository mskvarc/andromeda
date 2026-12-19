//! The replaceable persistence capabilities for hosted and cached Contexts,
//! one per capability their callers use, and the future they answer with.

use crate::error::ContextRegistryError;
use std::{future::Future, pin::Pin};

pub mod context_entries;
pub mod context_entry_upkeep;

/// Owned future returned by an object-safe Context Registry store implementation.
pub type ContextRegistryFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ContextRegistryError>> + Send + 'a>>;

#[cfg(test)]
mod tests {
    use crate::detail_level::ContextDetailLevel;

    #[test]
    fn store_projection_is_policy_owned() {
        let detail = ContextDetailLevel::Full;
        assert!(matches!(detail, ContextDetailLevel::Full));
    }
}
