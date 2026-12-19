//! The port entity-level clause 4.8 system times are read through, without
//! the states they belong to.

use crate::error::EntityError;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use futures::future::BoxFuture;
use std::collections::HashMap;

/// Reads entity-level clause 4.8 system times alone.
pub trait EntitySystemTimesReader: Send + Sync + 'static {
    /// Read system attributes keyed by entity identifier.
    fn get_sys_attrs_batch<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        ids: &'life2 [Identifier],
    ) -> BoxFuture<'async_trait, Result<HashMap<Identifier, SysAttrsSnapshot>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
