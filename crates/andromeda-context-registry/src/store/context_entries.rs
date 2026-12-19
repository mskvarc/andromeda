//! The port a Context is stored through under the identifier policy chose, and
//! read back by that identifier.

use crate::{
    creation_kind::ContextCreationKind,
    detail_level::ContextDetailLevel,
    fetched_context::FetchedContext,
    insertion::ContextInsertion,
    store::ContextRegistryFuture,
    stored_context::StoredContext,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::JsonLdContextId};
use url::Url;

/// Stores hosted and implicitly created Contexts, and reads what holds an
/// identifier, without exposing a backend.
pub trait ContextEntries: Send + Sync + 'static {
    /// Store a hosted or implicitly created Context under `identifier`,
    /// recording `serving_url` as the URL it is served under when one is known,
    /// unless a stored Context already holds that identifier.
    ///
    /// Which identifier a new Context takes is policy (clause 5.13.1 leaves it
    /// to the broker), so the caller chooses it and the store only reports
    /// whether it was free. An occupied identifier stores nothing and changes
    /// nothing.
    fn insert<'a>(
        &'a self,
        identifier: &'a JsonLdContextId,
        payload: &'a JsonLiteral,
        serving_url: &'a Url,
        kind: ContextCreationKind,
    ) -> ContextRegistryFuture<'a, ContextInsertion>;

    /// Fetch one stored Context using the requested projection.
    fn get<'a>(&'a self, identifier: &'a Identifier, detail_level: ContextDetailLevel) -> ContextRegistryFuture<'a, Option<FetchedContext>>;

    /// Load lifecycle information required for delete or reload.
    fn lookup<'a>(&'a self, identifier: &'a Identifier) -> ContextRegistryFuture<'a, Option<StoredContext>>;
}
