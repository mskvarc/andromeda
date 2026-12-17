//! The `@context` values of the tests on a user `@context` whose prefix terms begin the identifiers of the shared entity
//! (Tables 5.2.4-1, 5.2.6-1 and 5.2.37-1).
//!
//! The prefix `ex` is defined for the base [`BaseIdentifiers`](crate::base_identifiers::BaseIdentifiers) places every
//! identifier of a test under, and the prefix `inst` for the URNs the broker generates as `instanceId`, so JSON-LD IRI
//! compaction would shorten each identifier to a compact IRI. A name under the base is shortened by the same prefix.

use crate::{
    base_identifiers::BaseIdentifiersError,
    broker::BrokerClient,
    core_context::{InlineContextClientError, core_entry, under_inline_context},
};
use iri_rs::{Iri, iri};
use ngsi_ld::model::{Context, ContextEntry, InlineContext, InlineContextError};
use sonic_rs::{Value, json};

/// The prefix term defined for the base of a test's identifiers.
pub const PREFIX: &str = "ex";

/// The prefix term defined for the identifiers the broker generates for attribute instances.
pub const INSTANCE_PREFIX: &str = "inst";

/// The namespace of the `instanceId` the broker generates, `urn:ngsi-ld:attribute:instance:<uuid>`.
pub const GENERATED_INSTANCES: Iri<&str> = iri!("urn:ngsi-ld:attribute:instance:");

/// The definitions `{"ex": <base>, "inst": "urn:ngsi-ld:attribute:instance:"}` as JSON.
fn prefix_terms(base: &str) -> Value {
    json!({(PREFIX): base, (INSTANCE_PREFIX): GENERATED_INSTANCES.as_str()})
}

/// The inline context definition of the prefix terms for `base`.
///
/// # Errors
///
/// Returns [`InlineContextError`] when the definition does not read back as an object, which it always does.
pub fn prefix_definition(base: &str) -> Result<InlineContext, InlineContextError> {
    prefix_terms(base).to_string().parse()
}

/// The `@context` an `application/ld+json` body carries to define the prefix terms for `base`: their definition,
/// then the core `@context`.
///
/// # Errors
///
/// Returns [`BaseIdentifiersError`] when the core `@context` cannot be named.
pub fn prefixed_context(base: &str) -> Result<Context, BaseIdentifiersError> {
    Ok(Context::Multiple(vec![ContextEntry::Inline(prefix_definition(base)?), core_entry()?]))
}

/// `broker` writing every body as `application/ld+json` under the prefix terms for `base` followed by the core
/// `@context`, both carried in the body.
///
/// # Errors
///
/// Returns [`InlineContextClientError`] when the core `@context` cannot be named or the client refuses the `@context`.
pub fn under_prefix(broker: &BrokerClient, base: &str) -> Result<BrokerClient, InlineContextClientError> {
    under_inline_context(broker, &prefix_terms(base).to_string())
}

/// The `@context` document a context server hands out to define the prefix terms for `base`.
#[must_use]
pub fn prefix_document(base: &str) -> String {
    json!({"@context": prefix_terms(base)}).to_string()
}

/// The compact IRI `ex:<tail>` the prefix makes of the name `<base><tail>`.
#[must_use]
pub fn prefixed(tail: &str) -> String {
    format!("{PREFIX}:{tail}")
}

#[cfg(test)]
mod tests {
    use crate::identifier_prefix::{prefix_definition, prefix_document, prefixed};
    use googletest::prelude::*;

    #[gtest]
    fn the_definition_names_the_base_and_the_generated_instances() -> Result<()> {
        verify_that!(
            prefix_definition("https://test.andromeda/n/things/")?.to_string(),
            eq(r#"{"ex":"https://test.andromeda/n/things/","inst":"urn:ngsi-ld:attribute:instance:"}"#)
        )
    }

    #[gtest]
    fn the_document_wraps_the_definition_in_a_context() {
        expect_that!(
            prefix_document("things/"),
            eq(r#"{"@context":{"ex":"things/","inst":"urn:ngsi-ld:attribute:instance:"}}"#)
        );
    }

    #[gtest]
    fn a_prefixed_name_is_the_prefix_and_the_tail() {
        expect_that!(prefixed("speed"), eq("ex:speed"));
    }
}
