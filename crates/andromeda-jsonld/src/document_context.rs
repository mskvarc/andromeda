//! Turning a [`ContextSpec`] into the `@context` a document is processed under.
//!
//! Clause 5.5.7 gives the core context absolute precedence: it is appended
//! *last* so that, under JSON-LD 1.1's rule of later entries overriding earlier
//! ones, its definitions shadow any user context that redefines a core term (a
//! user `@vocab`, a redeclared `observedAt`). A user context still contributes
//! its own new terms; it just cannot override the core's. [`resolved_context`]
//! implements that order once, as JSON text assembled from the entries the
//! request named.
//!
//! An NGSI-LD document has no base IRI, so the value a document is processed
//! under leaves out every `@base` a user context writes that the broker gives
//! no effect: two requests whose contexts differ only in their `@base` process
//! the same value. [`written_context_key`] keeps them, for what is told apart
//! by the context as the client wrote it.
//!
//! The value is assembled once per spec, its references as written, and kept
//! with the spec. The context as written and the value read with the tenant's
//! stored contexts recognised are assembled again only where they differ from
//! it: where a `@base` was left out, and where a reference is relative.

use crate::{
    context_graph::reference_iri,
    context_spec::{ContextSpec, CoreContextPolicy},
    context_value::{ContextEntry, EntriesShape, LeftOutBase, NamedCore, WithoutCore, without_core, without_core_or_base, written_entries},
    engine::context_url::is_absolute_iri,
    hosted_context_recognizer::{HostedContextRecognizer, HostedReference},
};
use iri_rs::{IriBuf, IriRefBuf};
use std::{borrow::Cow, sync::Arc};

/// How the references a request named are read.
#[derive(Clone, Copy)]
pub enum ReferenceReading<'a> {
    /// As written, which is what identifies the context a spec selects.
    AsWritten,
    /// With every root-relative reference to one of the tenant's own stored
    /// `@context`s rewritten to its identifier, as the context is processed.
    Hosted(&'a dyn HostedContextRecognizer),
}

/// The `@context` a document is processed under: the contexts a request named,
/// in order and with their core references and the `@base` members the broker
/// gives no effect removed, then the core context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedContext {
    /// The value as JSON text, always an array.
    text: Arc<str>,
    /// The absolute references among its entries and the context each
    /// definition imports, in order: where the walk of its reference graph
    /// starts.
    references: Vec<IriBuf>,
    /// Whether a `@base` the client wrote was left out of the value.
    left_out_base: LeftOutBase,
    /// Whether an entry of the value is a relative reference, which a reading
    /// recognising the tenant's stored contexts may read otherwise.
    relative: RelativeReference,
}

/// Whether one of the contexts a value names is a relative reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelativeReference {
    /// At least one is.
    Present,
    /// Every reference is absolute.
    Absent,
}

impl ResolvedContext {
    /// The value as JSON text: an array of the contexts processed in order.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text, shared: what identifies the processed context everywhere it
    /// is kept, since two specs resolving to the same text process the same
    /// value.
    #[must_use]
    pub fn key(&self) -> Arc<str> {
        Arc::clone(&self.text)
    }

    /// The absolute references the value names directly or through a
    /// definition's `@import`.
    #[must_use]
    pub fn references(&self) -> &[IriBuf] {
        &self.references
    }
}

/// The context the request named (clause 6.3.5: a `Link` header or the body,
/// never both) comes first, its core references and the `@base` members the
/// broker gives no effect removed, and the core context last. Repeats are
/// kept: JSON-LD processes an `@context` array in order, so `[A, B, A]` leaves
/// A's definitions in force where `[A, B]` leaves B's, and clause 5.5.7
/// processes the context the call provided.
#[must_use]
pub fn resolved_context(spec: &ContextSpec, reading: ReferenceReading<'_>) -> ResolvedContext {
    let core = spec.effective_core_url();
    let WithoutCore {
        kept: entries, left_out_base, ..
    } = named_entries(spec, core.as_str(), reading, BaseMembers::LeftOut);
    let relative = if entries
        .iter()
        .any(|entry| matches!(entry, ContextEntry::Reference(reference) if !is_absolute_iri(reference)))
    {
        RelativeReference::Present
    } else {
        RelativeReference::Absent
    };
    let references = entries
        .iter()
        .filter_map(|entry| match entry {
            ContextEntry::Reference(reference) => reference_iri(reference, None),
            ContextEntry::Definition(definition) => definition.import().and_then(|import| reference_iri(&import, None)),
            ContextEntry::Null | ContextEntry::Malformed(_) => None,
        })
        .collect();
    ResolvedContext {
        text: Arc::from(written_entries(&entries, EntriesShape::Array)),
        references,
        left_out_base,
        relative,
    }
}

/// The `@context` a document written under `spec` is processed under, every
/// root-relative reference to one of the tenant's own stored `@context`s
/// read by `hosted` as its identifier ([`ReferenceReading::Hosted`]): the one
/// the spec keeps, its references as written, when none of them is relative,
/// since that reading leaves an absolute reference as it is.
#[must_use]
pub fn processed_context<'s>(spec: &'s ContextSpec, hosted: &dyn HostedContextRecognizer) -> Cow<'s, ResolvedContext> {
    let as_written = spec.resolved_context();
    match as_written.relative {
        RelativeReference::Absent => Cow::Borrowed(as_written),
        RelativeReference::Present => Cow::Owned(resolved_context(spec, ReferenceReading::Hosted(hosted))),
    }
}

/// The contexts `spec` names as the client wrote them, every `@base`
/// included, assembled as [`resolved_context`] assembles them, as JSON text:
/// two specs share it only when they name the same contexts, `@base` members
/// alike, the core context aside. A spec whose contexts carry no `@base` the
/// broker leaves out is written as the text it is processed under, which it
/// shares.
#[must_use]
pub fn written_context_key(spec: &ContextSpec) -> Arc<str> {
    let resolved = spec.resolved_context();
    match resolved.left_out_base {
        LeftOutBase::No => resolved.key(),
        LeftOutBase::Yes => {
            let core = spec.effective_core_url();
            let written = named_entries(spec, core.as_str(), ReferenceReading::AsWritten, BaseMembers::Kept);
            Arc::from(written_entries(&written.kept, EntriesShape::Array))
        }
    }
}

/// Whether the contexts assembled keep the `@base` members the client wrote.
#[derive(Clone, Copy)]
enum BaseMembers {
    /// Each `@base` the broker gives no effect is left out.
    LeftOut,
    /// Every `@base` stays as written.
    Kept,
}

/// The contexts `spec` names, read as `reading` asks, without their core
/// references and with the `@base` members `base` keeps, and `core` last.
fn named_entries<'s>(spec: &'s ContextSpec, core: &'s str, reading: ReferenceReading<'_>, base: BaseMembers) -> WithoutCore<'s> {
    let mut named = match spec.core_policy() {
        CoreContextPolicy::Only => WithoutCore {
            kept: Vec::with_capacity(1),
            named_core: NamedCore::No,
            left_out_base: LeftOutBase::No,
        },
        CoreContextPolicy::Append => {
            let named = spec.request_context().entries();
            let retained = match base {
                BaseMembers::LeftOut => without_core_or_base(named),
                BaseMembers::Kept => without_core(named),
            };
            WithoutCore {
                kept: retained.kept.into_iter().map(|entry| read_reference(entry, reading)).collect(),
                ..retained
            }
        }
    };
    named.kept.push(ContextEntry::reference(core));
    named
}

/// `entry`, a root-relative reference to one of the tenant's own stored
/// `@context`s rewritten to its identifier when `reading` asks for it.
///
/// A client that read a context from this broker may echo the path it read it
/// from as its `@context`. A request body has no base URL to resolve such a
/// reference against, so the processor could not dereference it; the
/// identifier is a URN, which the loader resolves from storage (clause 5.13.1
/// serves the document "on-demand"). An absolute reference is left as it is:
/// the loader recognises it when it is resolved. A relative reference that is
/// no IRI reference, or names no stored `@context` of the tenant, is left as
/// written for the processor to refuse.
fn read_reference<'a>(entry: ContextEntry<'a>, reading: ReferenceReading<'_>) -> ContextEntry<'a> {
    let ReferenceReading::Hosted(hosted) = reading else {
        return entry;
    };
    match entry {
        ContextEntry::Reference(reference) if !is_absolute_iri(&reference) => match IriRefBuf::new(reference.as_ref()) {
            Ok(relative) => match hosted.recognize(&relative) {
                HostedReference::Own(identifier) => ContextEntry::Reference(Cow::Owned(identifier.to_string())),
                HostedReference::Unrelated => ContextEntry::Reference(reference),
            },
            Err(_not_a_reference) => ContextEntry::Reference(reference),
        },
        other @ (ContextEntry::Null | ContextEntry::Reference(_) | ContextEntry::Definition(_) | ContextEntry::Malformed(_)) => other,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context_spec::ContextSpec,
        document_context::{ReferenceReading, processed_context, resolved_context, written_context_key},
        hosted_context_recognizer::{HostedContextRecognizer, HostedReference},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_lexicon::ngsi_ld_urn::JsonLdContextId;
    use andromeda_ngsi_ld_vocabulary::{
        NGSI_LD_CORE_CONTEXT_URL,
        core_context::{NGSI_LD_CORE_CONTEXT_V16_URL, NGSI_LD_CORE_CONTEXT_V18_URL},
    };
    use iri_rs::{IriBuf, IriRefBuf};
    use sonic_rs::json;
    use std::borrow::Cow;

    fn body(value: &sonic_rs::Value) -> ContextSpec {
        ContextSpec::from_body(JsonLiteral::admit(&value.to_string()).expect("an admissible context"))
    }

    /// The resolved context of `spec`, read as written, as JSON.
    fn resolved(spec: &ContextSpec) -> sonic_rs::Value {
        sonic_rs::from_str(resolved_context(spec, ReferenceReading::AsWritten).text()).expect("the resolved context is JSON")
    }

    #[test]
    fn a_link_context_comes_first_and_the_core_context_last() {
        let spec = ContextSpec::from_link(IriBuf::new("https://example.com/a".to_owned()).expect("a valid IRI"));
        pretty_assertions::assert_eq!(resolved(&spec), json!(["https://example.com/a", NGSI_LD_CORE_CONTEXT_URL]));
    }

    /// JSON-LD 1.1 processes an `@context` array in order, so a repeated
    /// context is processed again and keeps the last word on the terms it
    /// defines (clause 5.5.7: the context the call provided).
    #[test]
    fn a_repeated_request_context_is_kept_in_place() {
        let spec = body(&json!(["https://example.com/a", "https://example.com/b", "https://example.com/a"]));
        pretty_assertions::assert_eq!(
            resolved(&spec),
            json!([
                "https://example.com/a",
                "https://example.com/b",
                "https://example.com/a",
                NGSI_LD_CORE_CONTEXT_URL
            ])
        );
    }

    #[test]
    fn a_request_naming_no_context_gets_the_core_context() {
        pretty_assertions::assert_eq!(resolved(&ContextSpec::none()), json!([NGSI_LD_CORE_CONTEXT_URL]));
    }

    #[test]
    fn a_core_context_alias_the_request_named_is_replaced_by_the_canonical_one_last() {
        let spec = body(&json!(["https://example.com/compound.jsonld", NGSI_LD_CORE_CONTEXT_V16_URL.as_str()]));
        pretty_assertions::assert_eq!(resolved(&spec), json!(["https://example.com/compound.jsonld", NGSI_LD_CORE_CONTEXT_URL]));
    }

    #[test]
    fn a_body_context_is_kept_and_the_core_context_still_comes_last() {
        let spec = body(&json!("https://example.com/compound.jsonld"));
        pretty_assertions::assert_eq!(resolved(&spec), json!(["https://example.com/compound.jsonld", NGSI_LD_CORE_CONTEXT_URL]));
    }

    /// JSON-LD 1.1 section 4.1.10 and clause 5.5.7: a core context an inline
    /// definition imports is dropped like a referenced one, so the v1.9 core
    /// appended last is the only occurrence.
    #[test]
    fn a_core_context_an_inline_definition_imports_is_dropped_before_the_core_is_appended() {
        let spec = body(&json!({
            "@import": NGSI_LD_CORE_CONTEXT_V18_URL.as_str(),
            "speed": "https://example.com/speed"
        }));
        pretty_assertions::assert_eq!(resolved(&spec), json!([{ "speed": "https://example.com/speed" }, NGSI_LD_CORE_CONTEXT_URL]));
    }

    /// A definition that imported the core context and set nothing else but
    /// `@version` or `@protected` leaves nothing behind, as the presented
    /// context leaves nothing behind for it.
    #[test]
    fn a_definition_holding_only_a_core_import_and_version_leaves_nothing_behind() {
        let spec = body(&json!({ "@import": NGSI_LD_CORE_CONTEXT_V18_URL.as_str(), "@version": 1.1 }));
        pretty_assertions::assert_eq!(resolved(&spec), json!([NGSI_LD_CORE_CONTEXT_URL]));
    }

    /// The base the contexts below set.
    const BASE: &str = "http://example.org/things/";

    /// An NGSI-LD document has no base IRI, so the value a document is
    /// processed under leaves out a `@base` written alone, beside the core
    /// context, as `null` and as a relative reference, and keeps every other
    /// entry as written.
    #[test]
    fn a_base_is_left_out_of_the_value_a_document_is_processed_under() {
        let core = NGSI_LD_CORE_CONTEXT_URL.as_str();
        for (named, processed) in [
            (
                json!({"@base": BASE, "speed": "https://example.com/speed"}),
                json!([{"speed": "https://example.com/speed"}, core]),
            ),
            (json!([{"@base": BASE}, core]), json!([core])),
            (
                json!({"@base": null, "speed": "https://example.com/speed"}),
                json!([{"speed": "https://example.com/speed"}, core]),
            ),
            (
                json!({"@base": "things/", "speed": "https://example.com/speed"}),
                json!([{"speed": "https://example.com/speed"}, core]),
            ),
            (json!({"@base": BASE, "@version": 1.1}), json!([core])),
            (
                json!(["https://example.com/a", {"@base": BASE, "t": "https://example.com/t"}, "https://example.com/b"]),
                json!(["https://example.com/a", {"t": "https://example.com/t"}, "https://example.com/b", core]),
            ),
        ] {
            pretty_assertions::assert_eq!(resolved(&body(&named)), processed, "{named}");
        }
    }

    /// The members a definition keeps are written in the order the client
    /// wrote them.
    #[test]
    fn a_definition_losing_its_base_keeps_its_other_members_in_order() {
        let spec = ContextSpec::from_body(
            JsonLiteral::admit(&format!(
                r#"{{"@vocab":"https://example.com/v/","@base":"{BASE}","t":"https://example.com/t"}}"#
            ))
            .expect("an admissible context"),
        );
        pretty_assertions::assert_eq!(
            resolved_context(&spec, ReferenceReading::AsWritten).text(),
            format!(r#"[{{"@vocab":"https://example.com/v/","t":"https://example.com/t"}},"{NGSI_LD_CORE_CONTEXT_URL}"]"#)
        );
    }

    /// Two contexts that differ only in their `@base` are processed as one
    /// value, and written as two.
    #[test]
    fn contexts_differing_only_in_their_base_share_the_processed_value_not_the_written_key() {
        let speed = json!({"speed": "https://example.com/speed"});
        let first = body(&json!([{"@base": "http://example.org/a/"}, speed]));
        let second = body(&json!([{"@base": "http://example.org/b/"}, speed]));
        let unbased = body(&json!([speed]));

        pretty_assertions::assert_eq!(first.context_key(), second.context_key());
        pretty_assertions::assert_eq!(first.context_key(), unbased.context_key());
        assert_ne!(written_context_key(&first), written_context_key(&second));
        let written: sonic_rs::Value = sonic_rs::from_str(&written_context_key(&first)).expect("JSON");
        pretty_assertions::assert_eq!(written, json!([{"@base": "http://example.org/a/"}, speed, NGSI_LD_CORE_CONTEXT_URL]));
        pretty_assertions::assert_eq!(written_context_key(&unbased), unbased.context_key());
    }

    #[test]
    fn a_core_only_spec_names_the_core_context_alone() {
        pretty_assertions::assert_eq!(resolved(&ContextSpec::core_only()), json!([NGSI_LD_CORE_CONTEXT_URL]));
    }

    /// The references a walk of the reference graph starts from: absolute
    /// references and imports, never the relative ones nothing resolves.
    #[test]
    fn the_absolute_references_and_imports_are_where_the_reference_walk_starts() {
        let spec = body(&json!(["https://example.com/a", "relative.jsonld", {"@import": "https://example.com/b"}]));
        let resolved = resolved_context(&spec, ReferenceReading::AsWritten);
        let references: Vec<&str> = resolved.references().iter().map(IriBuf::as_str).collect();
        pretty_assertions::assert_eq!(
            references,
            vec!["https://example.com/a", "https://example.com/b", NGSI_LD_CORE_CONTEXT_URL.as_str()]
        );
    }

    /// The stored identifier the recogniser below knows.
    const STORED: &str = "urn:ngsi-ld:JsonLdContext:6f1c0e2a-3b5d-4e7f-8a9b-0c1d2e3f4a5b";

    /// Recognises the root-relative path of [`STORED`].
    #[derive(Debug)]
    struct StoredPath;

    impl HostedContextRecognizer for StoredPath {
        fn recognize(&self, reference: &IriRefBuf) -> HostedReference {
            if reference.as_str() == "/ngsi-ld/v1/jsonldContexts/stored" {
                HostedReference::Own(STORED.parse::<JsonLdContextId>().expect("a stored identifier"))
            } else {
                HostedReference::Unrelated
            }
        }
    }

    /// The specs the golden test reads, each named by what it holds.
    fn golden_specs() -> Vec<ContextSpec> {
        vec![
            ContextSpec::none(),
            ContextSpec::core_only(),
            ContextSpec::from_link(IriBuf::new("https://example.com/a".to_owned()).expect("a valid IRI")),
            body(&json!(["https://example.com/a", {"@base": BASE, "t": "https://example.com/t"}, "relative.jsonld"])),
            body(&json!({"@base": BASE})),
            body(&json!(["/ngsi-ld/v1/jsonldContexts/stored", "other.jsonld"])),
            body(&json!({"@import": NGSI_LD_CORE_CONTEXT_V18_URL.as_str(), "speed": "https://example.com/speed"})),
            body(&json!([{"speed": "https://example.com/speed"}, "https://example.com/b"])),
        ]
    }

    /// The text a spec processes under as written, the text it is written as,
    /// and the text it processes under with stored contexts read as their
    /// identifiers.
    #[test]
    fn golden_a_spec_is_processed_without_its_base_keyed_as_written_and_hosted_by_identifier() {
        let texts: Vec<[String; 3]> = golden_specs()
            .iter()
            .map(|spec| {
                [
                    spec.resolved_context().text().to_owned(),
                    written_context_key(spec).to_string(),
                    resolved_context(spec, ReferenceReading::Hosted(&StoredPath)).text().to_owned(),
                ]
            })
            .collect();
        let expected = [
            [r#"["CORE"]"#, r#"["CORE"]"#, r#"["CORE"]"#],
            [r#"["CORE"]"#, r#"["CORE"]"#, r#"["CORE"]"#],
            [
                r#"["https://example.com/a","CORE"]"#,
                r#"["https://example.com/a","CORE"]"#,
                r#"["https://example.com/a","CORE"]"#,
            ],
            [
                r#"["https://example.com/a",{"t":"https://example.com/t"},"relative.jsonld","CORE"]"#,
                r#"["https://example.com/a",{"@base":"http://example.org/things/","t":"https://example.com/t"},"relative.jsonld","CORE"]"#,
                r#"["https://example.com/a",{"t":"https://example.com/t"},"relative.jsonld","CORE"]"#,
            ],
            [r#"["CORE"]"#, r#"[{"@base":"http://example.org/things/"},"CORE"]"#, r#"["CORE"]"#],
            [
                r#"["/ngsi-ld/v1/jsonldContexts/stored","other.jsonld","CORE"]"#,
                r#"["/ngsi-ld/v1/jsonldContexts/stored","other.jsonld","CORE"]"#,
                r#"["STORED","other.jsonld","CORE"]"#,
            ],
            [
                r#"[{"speed":"https://example.com/speed"},"CORE"]"#,
                r#"[{"speed":"https://example.com/speed"},"CORE"]"#,
                r#"[{"speed":"https://example.com/speed"},"CORE"]"#,
            ],
            [
                r#"[{"speed":"https://example.com/speed"},"https://example.com/b","CORE"]"#,
                r#"[{"speed":"https://example.com/speed"},"https://example.com/b","CORE"]"#,
                r#"[{"speed":"https://example.com/speed"},"https://example.com/b","CORE"]"#,
            ],
        ];
        let spelled = |text: &str| text.replace("CORE", NGSI_LD_CORE_CONTEXT_URL.as_str()).replace("STORED", STORED);
        pretty_assertions::assert_eq!(texts, expected.iter().map(|row| row.map(spelled)).collect::<Vec<_>>());
    }

    /// A body naming `references` absolute contexts and no `@base`.
    fn referencing(references: usize) -> ContextSpec {
        let named = (0..references)
            .map(|index| format!(r#""https://example.com/{index}.jsonld""#))
            .collect::<Vec<_>>();
        ContextSpec::from_body(JsonLiteral::admit(&format!("[{}]", named.join(","))).expect("an admissible context"))
    }

    /// The allocations of writing the context key of `spec`, whose processed
    /// context is resolved already, a second time.
    fn written_key_allocations(spec: &ContextSpec) -> u64 {
        drop(spec.context_key());
        drop(written_context_key(spec));
        let mut written = None;
        let counted = allocation_counter::measure(|| written = Some(written_context_key(spec)));
        assert!(written.is_some());
        counted.count_total
    }

    /// Allocations writing the context key of a body naming 10 and 20
    /// contexts and no `@base`: none, the key being the processed text the
    /// spec keeps.
    const WRITTEN_KEY_ALLOCATIONS: [u64; 2] = [0, 0];

    /// The context a document is processed under, the tenant's stored
    /// contexts recognised, is the one that reading resolves to for every
    /// spec, and the one the spec keeps when it names no relative reference.
    #[test]
    fn the_processed_context_is_the_hosted_reading_and_borrowed_without_a_relative_reference() {
        for spec in golden_specs() {
            pretty_assertions::assert_eq!(
                *processed_context(&spec, &StoredPath),
                resolved_context(&spec, ReferenceReading::Hosted(&StoredPath))
            );
        }
        assert!(matches!(
            processed_context(&body(&json!(["https://example.com/a"])), &StoredPath),
            Cow::Borrowed(_)
        ));
        assert!(matches!(processed_context(&body(&json!(["other.jsonld"])), &StoredPath), Cow::Owned(_)));
    }

    #[test]
    fn writing_the_context_key_of_a_spec_without_a_base_makes_the_pinned_allocations() {
        let specs = [referencing(10), referencing(20)];
        pretty_assertions::assert_eq!(specs.each_ref().map(written_key_allocations), WRITTEN_KEY_ALLOCATIONS);
    }

    /// A request body has no base URL, so a root-relative reference to a
    /// stored context is processed under the identifier the tenant stores it
    /// under; any other relative reference is left for the processor.
    #[test]
    fn a_root_relative_reference_to_a_stored_context_is_processed_under_its_identifier() {
        let spec = body(&json!(["/ngsi-ld/v1/jsonldContexts/stored", "other.jsonld"]));
        let hosted = resolved_context(&spec, ReferenceReading::Hosted(&StoredPath));
        let read: sonic_rs::Value = sonic_rs::from_str(hosted.text()).expect("JSON");
        pretty_assertions::assert_eq!(read, json!([STORED, "other.jsonld", NGSI_LD_CORE_CONTEXT_URL]));
    }
}
