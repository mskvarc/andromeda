//! The port a retrieval, and the Linked Entities a query follows, read stored
//! Entities through, each with its entity-level clause 4.8 system times.

use crate::{error::EntityError, port::retrieved_entity::RetrievedEntity};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes};
use futures::future::BoxFuture;
use std::collections::HashMap;

/// Reads stored Entity states with their entity-level clause 4.8 system times.
pub trait RetrievedEntityReader: Send + Sync + 'static {
    /// Read one stored state together with its entity-level clause 4.8
    /// system times, in one read (clause 5.6.3 retrieval with `sysAttrs`).
    ///
    /// The state holds at least the Attributes `returned` lets the response
    /// hold; a reader may leave every other Attribute out, so the caller
    /// still narrows what it is handed. Each Attribute instance carries its
    /// own system times unless `instance_times` lets the reader leave them
    /// out.
    fn get_with_sys_attrs<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        id: &'life2 Identifier,
        returned: &'life3 ReturnedAttributes<'life4>,
        instance_times: InstanceSystemTimes,
    ) -> BoxFuture<'async_trait, Result<Option<RetrievedEntity>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait;
    /// Read stored entity states keyed by identifier, each with its
    /// entity-level clause 4.8 system times, in one read.
    fn get_batch<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        target: &'life1 ContextTarget,
        ids: &'life2 [Identifier],
    ) -> BoxFuture<'async_trait, Result<HashMap<Identifier, RetrievedEntity>, EntityError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait;
}
