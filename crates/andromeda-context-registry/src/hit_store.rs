//! The narrow persistence port for batched Context resolver hits.
//!
//! A flush first opens a writer, which holds what its write needs, so a flush
//! holds the readers of the counts off across the write alone and never while
//! the store keeps it waiting for a connection.

use crate::error::ContextRegistryError;
use andromeda_jsonld::hit_counter::HitDelta;
use std::{future::Future, pin::Pin};

/// Owned future returned by a Context hit writer.
pub type ContextHitStoreFuture<'a> = Pin<Box<dyn Future<Output = Result<(), ContextRegistryError>> + Send + 'a>>;

/// Owned future of the writer a Context hit store opens.
pub type ContextHitWriterFuture<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn ContextHitWriter + 'a>, ContextRegistryError>> + Send + 'a>>;

/// Durably applies additive resolver-hit deltas.
pub trait ContextHitStore: Send + Sync + 'static {
    /// A writer of hit deltas, once the store has handed out what its write
    /// needs.
    fn hit_writer(&self) -> ContextHitWriterFuture<'_>;
}

/// Writes resolver-hit deltas with what it holds.
pub trait ContextHitWriter: Send {
    /// Add every pending delta to its stored Context's hit count.
    fn flush_hits<'a>(&'a mut self, deltas: &'a [HitDelta]) -> ContextHitStoreFuture<'a>;
}

#[cfg(test)]
mod tests {
    use crate::hit_store::{ContextHitStoreFuture, ContextHitWriterFuture};

    #[test]
    fn hit_store_futures_are_send() {
        fn require_send<T: Send>() {}
        require_send::<ContextHitStoreFuture<'static>>();
        require_send::<ContextHitWriterFuture<'static>>();
    }
}
