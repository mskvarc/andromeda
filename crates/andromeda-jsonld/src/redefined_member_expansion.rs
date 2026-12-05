//! The JSON-LD processor a request's members written under a term redefining
//! a core term are expanded by, and the context they are expanded under.
//!
//! A body decoded straight into a resource holds such a member as written
//! (`HeldMember`), and the processor alone says what it means (clause 5.5.7):
//! the member is expanded as the one member of a node, under the request's
//! processed context, beside the same value written under the core term. An
//! admitted context whose terms redefine no core term carries none, so a
//! request without such a term pays nothing for it.

use crate::{
    core_term_values::{CoreTermValues, core_term_values},
    engine::{expansion_context::ExpansionContext, processor::JsonLdEngine},
    error::JsonLdError,
};
use andromeda_json_literal::JsonLiteral;
use iri_rs::IriBuf;
use jsonld::{BlankIdBuf, ExpandedDocument};
use std::{collections::BTreeMap, sync::Arc};

/// The processor and the processed request context members written under a
/// term redefining a core term are expanded with.
#[derive(Debug, Clone)]
pub struct RedefinedMemberExpansion {
    /// The processor, whose loader resolves what the context names.
    engine: JsonLdEngine,
    /// The request's processed context.
    context: Arc<ExpansionContext>,
}

impl RedefinedMemberExpansion {
    /// Expand under `context` with `engine`.
    #[must_use]
    pub(crate) const fn new(engine: JsonLdEngine, context: Arc<ExpansionContext>) -> RedefinedMemberExpansion {
        RedefinedMemberExpansion { engine, context }
    }

    /// The node `{key: value}` as the processor expands it under the request's
    /// context.
    ///
    /// # Errors
    ///
    /// Returns the processor's refusal of the node, typed as it types it.
    pub async fn expand_member(&self, key: &str, value: &JsonLiteral) -> Result<ExpandedDocument<IriBuf, BlankIdBuf>, JsonLdError> {
        let node = serde_json::to_vec(&BTreeMap::from([(key, value)]))?;
        self.context.expand_text(&self.engine, &node).await
    }

    /// What the core term `core` expands a value written under it to, under
    /// the request's context.
    #[must_use]
    pub fn core_term_values(&self, core: &str) -> CoreTermValues {
        core_term_values(self.context.active(), core)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        core_term_values::CoreTermValues,
        engine::processor::JsonLdEngine,
        redefined_member_expansion::RedefinedMemberExpansion,
        test_documents::literal,
    };
    use andromeda_json_literal::JsonLiteral;
    use iri_rs::IriBuf;
    use jsonld::{BlankIdBuf, ExpandedDocument, syntax::IntoJsonWithContext};
    use jstrict::Print;
    use rdfx::vocabulary::no_vocabulary;
    use serde_json::json;

    /// The expanded document as the processor prints it.
    fn printed(document: ExpandedDocument<IriBuf, BlankIdBuf>) -> String {
        document.into_json_with(no_vocabulary()).compact_print().to_string()
    }

    /// A member written under a term typed `@id` expands to a node reference
    /// where the core term, untyped, expands the same text to a string.
    #[tokio::test]
    async fn a_member_expands_under_the_term_it_is_written_with() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let spec = ContextSpec::from_body(literal(&json!({"q2": {"@id": "https://uri.etsi.org/ngsi-ld/q", "@type": "@id"}})));
        let context = engine.expansion_context(&spec).await.expect("the context processes");
        let expansion = RedefinedMemberExpansion::new(engine, context);
        let value = JsonLiteral::string("urn:x").expect("JSON");

        let under_term = printed(expansion.expand_member("q2", &value).await.expect("the member expands"));
        let under_core = printed(expansion.expand_member("q", &value).await.expect("the member expands"));

        pretty_assertions::assert_eq!(under_term, r#"[{"https://uri.etsi.org/ngsi-ld/q":[{"@id":"urn:x"}]}]"#);
        pretty_assertions::assert_eq!(under_core, r#"[{"https://uri.etsi.org/ngsi-ld/q":[{"@value":"urn:x"}]}]"#);
        pretty_assertions::assert_eq!(expansion.core_term_values("q"), CoreTermValues::Literals);
    }
}
