//! The port one stored Entity state is read through, without its version or
//! system times.

use crate::error::EntityError;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::future::BoxFuture;
use std::sync::Arc;

/// Reads one stored Entity state.
pub trait EntityStateReader: Send + Sync + 'static {
    /// Read one stored entity state.
    fn get<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
    ) -> BoxFuture<'async_trait, Result<Option<Arc<EntityState>>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
