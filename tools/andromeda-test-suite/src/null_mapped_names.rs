//! The `@context` the cases of an attribute name mapped to null write and read under: `dropped` is mapped to null by a
//! `null` definition and `nulled` by a `null` `@id` (JSON-LD 1.1 API, Create Term Definition step 14.1), and `kept`
//! names an IRI of its own. JSON-LD expansion drops a member written under either null-mapped term (Expansion
//! Algorithm step 13.3), which clause 5.5.7 applies to every NGSI-LD write.

use crate::{
    broker::BrokerClient,
    core_context::{InlineContextClientError, under_inline_context},
    entity_matcher::attribute_members,
    hosted_context::{HostedContext, HostedContextError},
};
use ngsi_ld::{
    http::ApiEndpointError,
    model::{Context, ContextEntry, Entity, InlineContext, InlineContextError, Output},
};

/// The inline `@context` definition every case writes under.
pub const NULL_MAPPING: &str = r#"{"dropped": null, "nulled": {"@id": null}, "kept": "https://example.org/kept"}"#;

/// Every name a member written as `dropped` or `nulled` could read back under: the terms themselves, and the IRIs the
/// `@vocab` of the Core `@context` would give them, which compaction under the null-mapping context leaves whole.
pub const DROPPED_NAMES: [&str; 4] = [
    "dropped",
    "nulled",
    "https://uri.etsi.org/ngsi-ld/default-context/dropped",
    "https://uri.etsi.org/ngsi-ld/default-context/nulled",
];

/// Why the clients of the null-mapping context could not be made.
#[derive(Debug, thiserror::Error)]
pub enum NullMappingError {
    /// The client writing the context in the body could not be made.
    #[error(transparent)]
    Writer(#[from] InlineContextClientError),
    /// The definition is not an inline `@context`.
    #[error(transparent)]
    Inline(#[from] InlineContextError),
    /// The broker did not store the context.
    #[error(transparent)]
    Hosted(#[from] HostedContextError),
    /// The client refused the stored context's reference.
    #[error(transparent)]
    Endpoint(#[from] ApiEndpointError),
}

/// The clients a case writes and reads with under the null-mapping context.
pub struct NullMappingClients {
    /// Writes every body as `application/ld+json`, the null-mapping context and the Core `@context` in its
    /// `@context` member.
    pub writer: BrokerClient,
    /// Names the null-mapping context, stored on the broker, in a `Link` header: for reads, for request paths and for
    /// `application/json` bodies.
    pub linked: BrokerClient,
}

impl NullMappingClients {
    /// The clients of `broker`, the null-mapping context stored in its tenant.
    ///
    /// # Errors
    ///
    /// Returns [`NullMappingError`] when the context cannot be written, stored or referenced.
    pub async fn of(broker: &BrokerClient) -> Result<NullMappingClients, NullMappingError> {
        let writer = under_inline_context(broker, NULL_MAPPING)?;
        let stored = HostedContext::add(broker, &Context::Single(ContextEntry::Inline(NULL_MAPPING.parse::<InlineContext>()?))).await?;
        let linked = broker.with_context(Context::Single(stored.entry()?))?;
        Ok(NullMappingClients { writer, linked })
    }
}

/// The names of [`DROPPED_NAMES`] `entity` holds an attribute under.
#[must_use]
pub fn dropped_names_held(entity: &Entity<Output>) -> Vec<&'static str> {
    DROPPED_NAMES.into_iter().filter(|name| attribute_members(entity, name).is_some()).collect()
}
