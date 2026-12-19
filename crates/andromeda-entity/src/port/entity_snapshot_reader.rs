//! The port stored Entity states are read through with the version token an
//! optimistic write commits against.

use crate::{entity_snapshot::EntitySnapshot, error::EntityError};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;
use std::collections::HashMap;

/// Reads stored Entity states with the version token an optimistic write
/// commits against, one at a time or many in one read.
pub trait EntitySnapshotReader: Send + Sync + 'static {
    /// Read one stored state with its optimistic version token.
    fn get_snapshot<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<EntitySnapshot>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
    /// Read versioned snapshots keyed by identifier.
    fn get_snapshot_batch<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        ids: &'life2 [Identifier],
    ) -> BoxFuture<'async_trait, Result<HashMap<Identifier, EntitySnapshot>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
