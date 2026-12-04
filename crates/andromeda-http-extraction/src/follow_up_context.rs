//! The `@context` a request is held to under an `EntityMap` (clause 5.5.14).
//!
//! A follow-up under a map uses the creating request's parameters, its
//! `@context` among them. That is the `@context` as the client wrote it,
//! every member included: a `@base` the broker gives no effect still tells
//! two requests apart, although both are processed as one value.

use andromeda_jsonld::{context_spec::ContextSpec, document_context::written_context_key};
use andromeda_ngsi_ld_request::follow_up_inputs::ContextReference;

/// Run `fingerprint` with the reference the request naming `context` is held
/// to under a map, and return what it returns.
///
/// The reference borrows the written context, which lives only for the call.
pub fn under_follow_up_context<T>(context: &ContextSpec, fingerprint: impl FnOnce(ContextReference<'_>) -> T) -> T {
    let written = written_context_key(context);
    fingerprint(ContextReference::new(&written))
}

#[cfg(test)]
mod tests {
    use crate::follow_up_context::under_follow_up_context;
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_request::follow_up_inputs::ContextReference;
    use andromeda_ngsi_ld_vocabulary::NGSI_LD_CORE_CONTEXT_URL;

    /// A body `@context` setting `base` beside one term.
    fn based(base: &str) -> ContextSpec {
        ContextSpec::from_body(
            JsonLiteral::admit(&format!(r#"[{{"@base":"{base}"}},{{"speed":"https://example.org/speed"}}]"#)).expect("an admissible context"),
        )
    }

    /// Whether the requests naming `first` and `second` are held to one
    /// reference.
    fn same_reference(first: &ContextSpec, second: &ContextSpec) -> bool {
        under_follow_up_context(first, |first| under_follow_up_context(second, |second| first == second))
    }

    /// Clause 5.5.14 holds a follow-up to the creating request's `@context`,
    /// so a body `@context` differing only in its `@base` is another
    /// reference, although both are processed as one value, and the same
    /// `@base` is the same reference.
    #[test]
    fn a_body_context_differing_only_in_its_base_is_another_follow_up_reference() {
        let created = based("http://example.org/a/");

        assert!(same_reference(&created, &based("http://example.org/a/")));
        assert!(!same_reference(&created, &based("http://example.org/b/")));
        pretty_assertions::assert_eq!(created.context_key(), based("http://example.org/b/").context_key());
    }

    /// The reference is the written `@context`, the core context last.
    #[test]
    fn the_reference_is_the_written_context_with_the_core_context_last() {
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        let expected = format!(r#"[{{"@base":"http://example.org/a/"}},{{"speed":"https://example.org/speed"}},"{core}"]"#);
        assert!(under_follow_up_context(&based("http://example.org/a/"), |reference| reference == ContextReference::new(&expected)));
    }
}
