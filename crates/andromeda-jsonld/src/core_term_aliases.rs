//! The terms a processed context defines for the core NGSI-LD terms.
//!
//! A request written under a user `@context` (clause 5.5.7) and a document
//! compacted under a request's context (JSON-LD 1.1 API section 6.2.2) may name
//! a core term by a term of the context: an alias of `@type`, a shorter term
//! for `ngsi-ld:hasValue`. Which terms do is a property of the processed
//! context alone, read here once for every reader of a compact document. A
//! term aliasing `@value`, `@language` or `@direction` is that keyword wherever
//! it is used (JSON-LD 1.1 section 4.1.6), and compaction writes a value object
//! under it, so it is read as the keyword too.
//!
//! Each such term is faithful or redefining. A faithful term expands a value as
//! the core term does, so a member under it is the core member. A redefining
//! term gives a value under it another meaning (JSON-LD 1.1 API, Value
//! Expansion, and the Expansion Algorithm from step 13 on): its definition's
//! type mapping, its language or direction where it has no type mapping, its
//! container other than `@set`, its index mapping, a property-scoped context or
//! its reverse flag differs from the core term's in the same active context.
//! Where both are typed `@json`, expansion takes the value whole before any
//! map container or index mapping is read, so only what still wraps the
//! literal counts: a list container, and a graph container that is no
//! identifier or index map. A term's `@nest`, `@prefix` and `@protected`
//! members are read only when compacting or defining terms, never when a value
//! under it is expanded, and change nothing.

use crate::container_terms::reshaping_container;
use andromeda_ngsi_ld_representation::core_term_aliases::CoreTermAliases;
use andromeda_ngsi_ld_vocabulary::{expanded_to_compact, keyword};
use jsonld::{
    BlankIdBuf,
    ContainerKind,
    Context,
    Direction,
    IriBuf,
    LenientLangTag,
    Nullable,
    Term,
    Type,
    context::{BindingRef, NormalTermDefinition},
    syntax::Keyword,
};

/// The containers whose presence changes what a value under a term expands
/// to; `@set` alone changes nothing on expansion.
pub(crate) const EXPANDING_CONTAINERS: [ContainerKind; 6] = [
    ContainerKind::List,
    ContainerKind::Language,
    ContainerKind::Index,
    ContainerKind::Id,
    ContainerKind::Type,
    ContainerKind::Graph,
];

/// What a term's container does to a value expansion takes whole as a JSON
/// literal (JSON-LD 1.1 API, Expansion Algorithm steps 13.11 and 13.12). The
/// map containers are read only in steps 13.7 and 13.8, which a term typed
/// `@json` never reaches (step 13.6), and so is its index mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LiteralWrapping {
    /// A list container wraps the literal in a list object.
    list: bool,
    /// A graph container wraps it in a graph object, unless it is an
    /// identifier or index map as well.
    graph: bool,
}

impl LiteralWrapping {
    /// What the container of `definition` does to a JSON literal.
    fn of(definition: &NormalTermDefinition) -> LiteralWrapping {
        let container = definition.container;
        LiteralWrapping {
            list: container.contains(ContainerKind::List),
            graph: container.contains(ContainerKind::Graph) && !container.contains(ContainerKind::Id) && !container.contains(ContainerKind::Index),
        }
    }
}

/// Every term `context` defines for a core term, mapped to that core term and
/// classed faithful or redefining, beside the clause 4.4 keyword spellings
/// every context reads.
#[must_use]
pub fn core_term_aliases(context: &Context<IriBuf, BlankIdBuf>) -> CoreTermAliases {
    let mut aliases = CoreTermAliases::keyword_spellings().clone(); // clone: the table of this context extends the shared one
    for binding in context.definitions() {
        let (term, definition) = match binding {
            BindingRef::Normal(term, definition) => (term.as_str(), definition),
            BindingRef::Type(_) => continue,
        };
        match definition.value() {
            Some(Term::Keyword(Keyword::Id)) => aliases.alias(term, keyword::ID_ALIAS),
            Some(Term::Keyword(Keyword::Type)) => aliases.alias(term, keyword::TYPE_ALIAS),
            Some(Term::Keyword(Keyword::Value)) => aliases.alias(term, keyword::VALUE),
            Some(Term::Keyword(Keyword::Language)) => aliases.alias(term, keyword::LANGUAGE),
            Some(Term::Keyword(Keyword::Direction)) => aliases.alias(term, keyword::DIRECTION),
            Some(Term::Id(id)) => {
                if let Some(core) = expanded_to_compact(id.as_str()) {
                    if redefines(context, definition, core) {
                        match reshaping_container(definition) {
                            Some(container) => aliases.redefine_within(term, core, container),
                            None => aliases.redefine(term, core),
                        }
                    } else {
                        aliases.alias(term, core);
                    }
                }
            }
            Some(Term::Keyword(_) | Term::Null) | None => {}
        }
    }
    aliases
}

/// Whether `definition`, a term for the core term `core`, expands a value
/// otherwise than the core term's definition in `context`. A core term
/// `context` holds no definition for (a term of a scoped context) has none to
/// compare with, so every term for it redefines it.
fn redefines(context: &Context<IriBuf, BlankIdBuf>, definition: &NormalTermDefinition, core: &str) -> bool {
    let Some(core_definition) = context.get_normal(core) else {
        return true;
    };
    let json_literal = type_mapping(definition) == Some(&Type::Json) && type_mapping(core_definition) == Some(&Type::Json);
    let reshapes = if json_literal {
        LiteralWrapping::of(definition) != LiteralWrapping::of(core_definition)
    } else {
        definition.index != core_definition.index
            || EXPANDING_CONTAINERS
                .iter()
                .any(|kind| definition.container.contains(*kind) != core_definition.container.contains(*kind))
    };
    definition.reverse_property != core_definition.reverse_property
        || definition.context != core_definition.context
        || reshapes
        || type_mapping(definition) != type_mapping(core_definition)
        || (type_mapping(definition).is_none()
            && (language(context, definition) != language(context, core_definition) || direction(context, definition) != direction(context, core_definition)))
}

/// The type mapping a term gives a value, `@none` read as no mapping.
pub(crate) fn type_mapping(definition: &NormalTermDefinition) -> Option<&Type<IriBuf>> {
    definition.typ.as_ref().filter(|typ| **typ != Type::None)
}

/// The language a string under a term with no type mapping is tagged with:
/// the term's own, `null` included, else the context's default.
fn language<'c>(context: &'c Context<IriBuf, BlankIdBuf>, definition: &'c NormalTermDefinition) -> Option<&'c LenientLangTag> {
    match &definition.language {
        Some(Nullable::Some(tag)) => Some(tag.as_lenient_lang_tag_ref()),
        Some(Nullable::Null) => None,
        None => context.default_language(),
    }
}

/// The direction a string under a term with no type mapping is given: the
/// term's own, `null` included, else the context's default.
fn direction(context: &Context<IriBuf, BlankIdBuf>, definition: &NormalTermDefinition) -> Option<Direction> {
    match definition.direction {
        Some(Nullable::Some(direction)) => Some(direction),
        Some(Nullable::Null) => None,
        None => context.default_base_direction(),
    }
}

#[cfg(test)]
mod tests {
    use crate::{context_spec::ContextSpec, core_term_aliases::core_term_aliases, engine::processor::JsonLdEngine, test_documents::literal};
    use andromeda_ngsi_ld_representation::core_term_aliases::CoreTermAliases;
    use andromeda_ngsi_ld_vocabulary::expanded_to_compact;
    use jsonld::syntax::IntoJsonWithContext;
    use jstrict::Print;
    use rdfx::vocabulary::no_vocabulary;
    use serde_json::{Value, json};
    use std::borrow::Cow;

    /// The IRI of `hasValue`.
    const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

    /// The IRI of `hasJSON`.
    const HAS_JSON: &str = "https://uri.etsi.org/ngsi-ld/hasJSON";

    /// The aliases of `context`, processed with the Core `@context` appended.
    async fn aliases_of(context: &Value) -> CoreTermAliases {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine
            .expansion_context(&ContextSpec::from_body(literal(context)))
            .await
            .expect("the context processes");
        core_term_aliases(processed.active())
    }

    /// Whether `term` of `context` redefines the core term it stands for.
    async fn redefines(context: &Value, term: &str) -> bool {
        let aliases = aliases_of(context).await;
        assert!(aliases.stands_for_core_term(term), "{term} stands for a core term");
        aliases.redefining_term(term).is_some()
    }

    /// Every value carrier names its core term, which an alias is read as.
    #[test]
    fn every_value_carrier_resolves_to_its_core_term() {
        for (iri, core) in [
            ("https://uri.etsi.org/ngsi-ld/hasValue", "value"),
            ("https://uri.etsi.org/ngsi-ld/hasObject", "object"),
            ("https://uri.etsi.org/ngsi-ld/hasJSON", "json"),
            ("https://uri.etsi.org/ngsi-ld/hasVocab", "vocab"),
            ("https://uri.etsi.org/ngsi-ld/hasLanguageMap", "languageMap"),
            ("https://uri.etsi.org/ngsi-ld/hasValueList", "valueList"),
            ("https://uri.etsi.org/ngsi-ld/hasObjectList", "objectList"),
        ] {
            pretty_assertions::assert_eq!(expanded_to_compact(iri), Some(core), "{iri}");
        }
    }

    #[tokio::test]
    async fn a_context_term_for_type_aliases_type() {
        let aliases = aliases_of(&json!({"kind": "@type", "ident": "@id"})).await;
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("kind")), "type");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("ident")), "id");
        assert!(!aliases.redefines_core_terms());
    }

    /// JSON-LD 1.1 section 4.1.6: an alias of a keyword is that keyword, so a
    /// value object written under aliases of `@value`, `@language` and
    /// `@direction` reads as one.
    #[tokio::test]
    async fn a_context_term_for_a_value_object_keyword_aliases_the_keyword() {
        let aliases = aliases_of(&json!({"val": "@value", "lng": "@language", "dir": "@direction"})).await;
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("val")), "@value");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("lng")), "@language");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("dir")), "@direction");
        assert!(!aliases.redefines_core_terms());
    }

    #[tokio::test]
    async fn a_context_term_for_has_value_aliases_value() {
        let aliases = aliases_of(&json!({"v": HAS_VALUE})).await;
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("v")), "value");
        assert!(aliases.redefining_term("v").is_none());
    }

    /// Clause 4.5.9: a term for `ngsi-ld:hasValues` aliases the `values`
    /// plural of the simplified temporal representation.
    #[tokio::test]
    async fn a_context_term_for_has_values_aliases_values() {
        let aliases = aliases_of(&json!({"vals": "https://uri.etsi.org/ngsi-ld/hasValues"})).await;
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("vals")), "values");
    }

    /// A context aliasing no core term still reads the clause 4.4 keyword
    /// spellings.
    #[tokio::test]
    async fn a_context_aliasing_nothing_reads_the_keyword_spellings() {
        let aliases = aliases_of(&json!({"speed": "https://example.org/speed"})).await;
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("@type")), "type");
        pretty_assertions::assert_eq!(aliases.core_name(Cow::Borrowed("speed")), "speed");
    }

    /// The Core `@context` defines each core term under its own name, so it
    /// aliases nothing beyond the keyword spellings.
    #[tokio::test]
    async fn the_core_context_aliases_only_the_keyword_spellings() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let processed = engine.expansion_context(&ContextSpec::core_only()).await.expect("the core context processes");
        pretty_assertions::assert_eq!(&core_term_aliases(processed.active()), CoreTermAliases::keyword_spellings());
    }

    /// JSON-LD 1.1 API Value Expansion: a type mapping coerces a value under
    /// the term, a language or direction tags its strings, and every container
    /// but `@set` reshapes what it holds (Expansion Algorithm steps 13.7 to
    /// 13.9 and 13.13); a property-scoped context and `@reverse` change how
    /// the value is read (steps 13.2 and 13.4.3).
    #[tokio::test]
    async fn a_term_whose_definition_changes_how_a_value_expands_redefines_its_core_term() {
        for definition in [
            json!({"@id": HAS_VALUE, "@type": "@json"}),
            json!({"@id": HAS_VALUE, "@type": "@json", "@container": "@set"}),
            json!({"@id": HAS_VALUE, "@type": "https://example.org/Celsius"}),
            json!({"@id": HAS_VALUE, "@type": "@id"}),
            json!({"@id": HAS_VALUE, "@type": "@vocab"}),
            json!({"@id": HAS_VALUE, "@language": "fr"}),
            json!({"@id": HAS_VALUE, "@direction": "rtl"}),
            json!({"@id": HAS_VALUE, "@container": "@list"}),
            json!({"@id": HAS_VALUE, "@container": "@language"}),
            json!({"@id": HAS_VALUE, "@container": "@index"}),
            json!({"@id": HAS_VALUE, "@container": ["@index", "@set"]}),
            json!({"@id": HAS_VALUE, "@container": "@id"}),
            json!({"@id": HAS_VALUE, "@container": "@type"}),
            json!({"@id": HAS_VALUE, "@container": "@graph"}),
            json!({"@id": HAS_VALUE, "@context": {"x": "https://example.org/x"}}),
            json!({"@reverse": HAS_VALUE}),
        ] {
            assert!(redefines(&json!({"t": definition}), "t").await, "{definition}");
        }
    }

    /// A term whose definition has the Core term's effect on expansion is a
    /// plain rename: the Core definition repeated, `@type: @none` where the
    /// core term has no type mapping, a `@set` container, or a `@nest`,
    /// `@prefix` or `@protected` member, which expansion does not read.
    #[tokio::test]
    async fn a_term_with_the_core_terms_effect_on_expansion_is_faithful() {
        for (context, term) in [
            (json!({"t": HAS_VALUE}), "t"),
            (json!({"t": {"@id": HAS_VALUE, "@type": "@none"}}), "t"),
            (json!({"t": {"@id": HAS_VALUE, "@container": "@set"}}), "t"),
            (json!({"t": {"@id": HAS_VALUE, "@nest": "@nest"}}), "t"),
            (json!({"n": "@nest", "t": {"@id": HAS_VALUE, "@nest": "n"}}), "t"),
            (json!({"t": {"@id": HAS_VALUE, "@protected": true}}), "t"),
            (json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@id"}}), "t"),
            (
                json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasJSON", "@type": "@json", "@container": "@set"}}),
                "t",
            ),
            (json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasValueList", "@container": "@list"}}), "t"),
            (
                json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/hasLanguageMap", "@container": "@language"}}),
                "t",
            ),
            (
                json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/observedAt", "@type": "https://uri.etsi.org/ngsi-ld/DateTime"}}),
                "t",
            ),
            (json!({"@language": "fr", "t": {"@id": HAS_VALUE, "@language": "fr"}}), "t"),
        ] {
            assert!(!redefines(&context, term).await, "{context}");
        }
    }

    /// A term that drops the core term's own coercion redefines it: under
    /// `hasObject` without `@type: @id` a string is a literal, under
    /// `hasValueList` without `@list` an array is a set.
    #[tokio::test]
    async fn a_term_dropping_the_core_terms_coercion_redefines_it() {
        for definition in [
            json!("https://uri.etsi.org/ngsi-ld/hasObject"),
            json!("https://uri.etsi.org/ngsi-ld/hasValueList"),
            json!("https://uri.etsi.org/ngsi-ld/hasLanguageMap"),
            json!("https://uri.etsi.org/ngsi-ld/hasJSON"),
            json!("https://uri.etsi.org/ngsi-ld/observedAt"),
        ] {
            assert!(redefines(&json!({"t": definition}), "t").await, "{definition}");
        }
    }

    /// Expansion takes a value under a term typed `@json` whole (JSON-LD 1.1
    /// API, Expansion Algorithm step 13.6), so a language, index or identifier
    /// map never reshapes it (steps 13.7 and 13.8): beside the core term's own
    /// `@json` such a container changes nothing. A list container still wraps
    /// the literal (step 13.11), and so does a graph container that is no
    /// identifier or index map (step 13.12).
    #[tokio::test]
    async fn only_a_list_or_plain_graph_container_redefines_a_core_term_typed_json() {
        for container in [
            json!("@index"),
            json!(["@index", "@set"]),
            json!("@language"),
            json!("@id"),
            json!(["@graph", "@index"]),
            json!(["@graph", "@id"]),
            json!(["@graph", "@index", "@set"]),
            json!(["@graph", "@id", "@set"]),
        ] {
            let context = json!({"t": {"@id": HAS_JSON, "@type": "@json", "@container": container}});
            assert!(!redefines(&context, "t").await, "{context}");
        }
        for container in [json!("@list"), json!("@graph"), json!(["@graph", "@set"])] {
            let context = json!({"t": {"@id": HAS_JSON, "@type": "@json", "@container": container}});
            assert!(redefines(&context, "t").await, "{context}");
        }
    }

    /// The processor's own reading of the containers above: under a graph
    /// container that is an identifier or index map, a term typed `@json`
    /// expands a value to the JSON literal the core `json` term expands it to,
    /// and under a plain graph container to a graph object around it.
    #[tokio::test]
    async fn the_processor_wraps_a_json_literal_only_under_a_plain_graph_container() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let value = json!({"a": [1, {"b": "c"}]});
        let core = expanded(&engine, &json!({}), &json!({"json": value})).await;
        for (container, wraps) in [(json!(["@graph", "@index"]), false), (json!(["@graph", "@id"]), false), (json!("@graph"), true)] {
            let context = json!({"t": {"@id": HAS_JSON, "@type": "@json", "@container": container}});
            let under_term = expanded(&engine, &context, &json!({"t": value})).await;
            pretty_assertions::assert_eq!(under_term != core, wraps, "{container}: {under_term} against {core}");
        }
    }

    /// The JSON-LD processor's expansion of `body` under `context`, the Core
    /// `@context` appended, printed.
    async fn expanded(engine: &JsonLdEngine, context: &Value, body: &Value) -> String {
        let processed = engine
            .expansion_context(&ContextSpec::from_body(literal(context)))
            .await
            .expect("the context processes");
        processed
            .expand_text(engine, body.to_string().as_bytes())
            .await
            .expect("the body expands")
            .into_json_with(no_vocabulary())
            .compact_print()
            .to_string()
    }

    /// A property-scoped context other than the core term's own changes how
    /// a value under the term expands, however the core term scopes one.
    #[tokio::test]
    async fn a_scoped_context_other_than_the_core_terms_redefines_it() {
        let context = json!({"t": {"@id": "https://uri.etsi.org/ngsi-ld/ngsildproof", "@context": {"x": "https://example.org/x"}}});
        assert!(redefines(&context, "t").await, "{context}");
    }

    /// Under a context default `@language`, the core term tags its strings
    /// and a term with `@language: null` does not; with no default, a term
    /// with `@language: null` tags nothing either.
    #[tokio::test]
    async fn a_null_language_redefines_only_against_a_context_default() {
        let untagged = json!({"@id": HAS_VALUE, "@language": null});
        assert!(redefines(&json!({"@language": "fr", "t": untagged}), "t").await);
        assert!(!redefines(&json!({"t": untagged}), "t").await);
        let undirected = json!({"@id": HAS_VALUE, "@direction": null});
        assert!(redefines(&json!({"@direction": "rtl", "t": undirected}), "t").await);
    }
}
