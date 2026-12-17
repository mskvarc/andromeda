//! The values the walk compacts itself held to the processor: every value a
//! key's rule writes bare is the value the processor writes, under every term
//! definition that decides value compaction, and every identifier the walk
//! takes for its own IRI compaction is the processor's compaction of it.

use crate::{
    array_form::ArrayForm,
    compacted::Compacted,
    compacted_key::CompactedKey,
    differential_tests::offline_engine,
    node_target::node_identifier,
    reserved_terms::{IriTerm, reserved},
    selection::{KeyScope, SelectedTerm},
    term_context::TermContext,
    value_rule::ValueRule,
};
use andromeda_json_literal::{JsonLiteral, processor_json::processor_string};
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_lexicon::uri::Uri;
use jsonld::{Container, Direction, IriBuf, LangString, Term, Value, object::Literal, syntax::LenientLangTagBuf};
use sonic_rs::{JsonContainerTrait, JsonValueMutTrait, Value as Json, json};
use std::{fmt::Debug, sync::Arc};

/// The member every key names.
const MEMBER: &str = "https://example.org/m";

/// A context whose terms of [`MEMBER`] differ in every mapping value
/// compaction reads, with `defaults` merged in.
fn value_terms(defaults: &Json) -> Json {
    let mut context = json!({
        "txt": MEMBER,
        "dt": {"@id": MEMBER, "@type": "https://uri.etsi.org/ngsi-ld/DateTime"},
        "int": {"@id": MEMBER, "@type": "http://www.w3.org/2001/XMLSchema#integer"},
        "ref": {"@id": MEMBER, "@type": "@id"},
        "voc": {"@id": MEMBER, "@type": "@vocab"},
        "js": {"@id": MEMBER, "@type": "@json"},
        "none": {"@id": MEMBER, "@type": "@none"},
        "en": {"@id": MEMBER, "@language": "en"},
        "nolang": {"@id": MEMBER, "@language": null},
        "rtl": {"@id": MEMBER, "@direction": "rtl"},
        "nodir": {"@id": MEMBER, "@direction": null}
    });
    if let (Some(terms), Some(defaults)) = (context.as_object_mut(), defaults.as_object()) {
        terms.extend(defaults);
    }
    context
}

/// The terms of `context`, processed as a request context.
async fn terms_under(context: &Json) -> TermContext {
    terms_writing(context, IdentifierCompaction::Whole).await
}

/// The terms of `context`, processed as a request context whose documents
/// write identifiers as `identifiers` says.
async fn terms_writing(context: &Json, identifiers: IdentifierCompaction) -> TermContext {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    TermContext::new(
        offline_engine().compactor(&spec).processed_context().await.expect("the context processes"),
        identifiers,
    )
}

/// `key` as the walk selects it under `terms`.
fn selected(terms: &TermContext, key: &str) -> SelectedTerm {
    SelectedTerm::new(
        CompactedKey::checked(Arc::from(key)),
        Container::None,
        ArrayForm::Collapsed,
        ValueRule::of(terms.context(), key),
        KeyScope::Unscoped,
    )
}

/// A string tagged with `language` and `direction`.
fn tagged(text: &str, language: &str, direction: Option<Direction>) -> Value<IriBuf> {
    let language = LenientLangTagBuf::from(language.to_owned());
    Value::LangString(LangString::new(text.into(), Some(language), direction).expect("a tagged string"))
}

/// Every shape of value object the walk writes.
fn values() -> Vec<Value<IriBuf>> {
    let integer = IriBuf::new("http://www.w3.org/2001/XMLSchema#integer".to_owned()).expect("an IRI");
    vec![
        Value::Literal(Literal::String("x".into()), None),
        Value::Literal(Literal::Number("5.50".parse().expect("a number")), None),
        Value::Literal(Literal::Boolean(true), None),
        Value::Literal(Literal::Null, None),
        Value::Literal(Literal::String("2026-01-01T00:00:00Z".into()), Some(reserved().date_time.clone())),
        Value::Literal(Literal::String("5".into()), Some(integer)),
        tagged("x", "en", None),
        tagged("x", "fr", Some(Direction::Ltr)),
        Value::Json(processor_string("j")),
    ]
}

/// A value compacted under a key, rendered.
fn rendered(compacted: Result<Compacted<'_>, impl Debug>) -> String {
    match compacted {
        Ok(compacted) => sonic_rs::to_string(&compacted).expect("the value renders"),
        Err(refused) => format!("{refused:?}"),
    }
}

/// JSON-LD 1.1 API, Value Compaction: every value object compacted under
/// every key, with no default language or direction, with a default
/// language, and with a default base direction, is what the processor writes;
/// and the keys whose mappings say nothing the value does not write a
/// literal bare without the processor.
#[tokio::test]
async fn every_value_compacts_by_its_key_rule_as_the_processor_compacts_it() {
    let keys = [
        "txt",
        "dt",
        "int",
        "ref",
        "voc",
        "js",
        "none",
        "en",
        "nolang",
        "rtl",
        "nodir",
        "https://example.org/other",
    ];
    let mut bare = 0_usize;
    for defaults in [json!({}), json!({"@language": "fr"}), json!({"@direction": "ltr"})] {
        let terms = terms_under(&value_terms(&defaults)).await;
        for key in keys {
            let key = selected(&terms, key);
            for value in values() {
                bare += usize::from(key.values().bare(&value).is_some());
                pretty_assertions::assert_eq!(
                    rendered(terms.value(&value, &key)),
                    rendered(terms.processor_value(&value, key.key())),
                    "{value:?} under {} with {defaults}",
                    key.key()
                );
            }
        }
    }
    assert!(bare > 20, "only {bare} values were written bare");
}

#[tokio::test]
async fn a_key_rule_reads_the_type_language_and_direction_in_force() {
    let plain = terms_under(&value_terms(&json!({}))).await;
    let french = terms_under(&value_terms(&json!({"@language": "fr"}))).await;
    let cases = [
        (&plain, "txt", ValueRule::Bare),
        (&plain, "nolang", ValueRule::Bare),
        (&plain, "en", ValueRule::BareUnlessString),
        (&plain, "rtl", ValueRule::BareUnlessString),
        (&plain, "dt", ValueRule::DateTime),
        (&plain, "ref", ValueRule::Identifier),
        (&plain, "int", ValueRule::Processor),
        (&plain, "voc", ValueRule::Processor),
        (&plain, "js", ValueRule::Json),
        (&plain, "none", ValueRule::Processor),
        (&plain, "https://example.org/other", ValueRule::Bare),
        (&french, "txt", ValueRule::BareUnlessString),
        (&french, "nolang", ValueRule::Bare),
        (&french, "nodir", ValueRule::BareUnlessString),
    ];
    for (terms, key, rule) in cases {
        pretty_assertions::assert_eq!(ValueRule::of(terms.context(), key), rule, "{key}");
    }
}

/// JSON-LD 1.1 API, Value Compaction: a `@json` value under a term typed
/// `@json` compacts to its JSON, which the walk reads from the literal's text,
/// and under any other key to the value object the processor writes; either
/// way the walk writes what the processor writes, under every key, with no
/// default language or direction and with each.
#[tokio::test]
async fn every_json_literal_compacts_under_every_key_as_the_processor_compacts_it() {
    let keys = [
        "txt",
        "dt",
        "int",
        "ref",
        "voc",
        "js",
        "none",
        "en",
        "nolang",
        "rtl",
        "nodir",
        "https://example.org/other",
    ];
    let literals = ["null", "[]", "[1,[2.50]]", r#"{"b":1,"a":{"d":"x\"y\u00e9","c":[true]}}"#, r#""x""#, "-0"]
        .map(|text| JsonLiteral::admit(text).expect("an admitted literal"));
    let mut by_rule = 0_usize;
    for defaults in [json!({}), json!({"@language": "fr"}), json!({"@direction": "ltr"})] {
        let terms = terms_under(&value_terms(&defaults)).await;
        for key in keys {
            let key = selected(&terms, key);
            for literal in &literals {
                by_rule += usize::from(key.values() == ValueRule::Json);
                let processor = Value::Json(literal.to_processor_json().expect("the processor reads the literal"));
                pretty_assertions::assert_eq!(
                    rendered(terms.json_value(literal, &key)),
                    rendered(terms.processor_value(&processor, key.key())),
                    "{literal} under {} with {defaults}",
                    key.key()
                );
            }
        }
    }
    assert_eq!(by_rule, 3 * literals.len(), "only the key typed `@json` reads its literals itself");
}

/// The core context's `coordinates` and `bbox` terms have no type mapping and
/// the core context no default language or direction, so the ordinates of a
/// geometry written position by position are written bare.
#[tokio::test]
async fn the_ordinates_of_a_written_geometry_compact_to_their_numbers() {
    let spec = ContextSpec::core_only();
    let core = TermContext::new(
        offline_engine().compactor(&spec).processed_context().await.expect("the core context processes"),
        IdentifierCompaction::Whole,
    );
    let ordinate = Value::Literal(Literal::Number("13.5".parse().expect("a number")), None);
    for key in ["coordinates", "bbox"] {
        let key = selected(&core, key);
        pretty_assertions::assert_eq!(key.values(), ValueRule::Bare, "{}", key.key());
        pretty_assertions::assert_eq!(rendered(core.value(&ordinate, &key)), "13.5", "{}", key.key());
    }
}

/// JSON-LD 1.1 API, IRI Compaction with `vocab` false: an `@id` is written as
/// it is unless its scheme is a term or, where identifiers are written as
/// compact IRIs, a prefix term shortens it. The walk takes an identifier for
/// its own compaction only where the processor writes it unchanged. A `@base`
/// the request context sets leaves no base IRI to make an identifier relative
/// to, whatever its value, since an NGSI-LD document has none.
#[tokio::test]
async fn an_identifier_taken_as_its_own_compaction_is_what_the_processor_writes() {
    let cases = [
        (json!({}), "urn:ngsi-ld:Vehicle:1", (true, true), (true, true)),
        (json!({"v1": "urn:ngsi-ld:Vehicle:1"}), "urn:ngsi-ld:Vehicle:1", (true, true), (true, true)),
        (
            json!({"ex": "http://example.org/vehicle/"}),
            "http://example.org/vehicle/v1",
            (true, true),
            (false, false),
        ),
        (
            json!({"ex": "http://example.org/vehicle/"}),
            "http://example.org/vehicle/",
            (true, true),
            (true, true),
        ),
        (json!({"@base": "http://example.org/"}), "http://example.org/a", (true, true), (true, true)),
        (json!({"@base": "http://example.org/"}), "urn:ngsi-ld:Vehicle:1", (true, true), (true, true)),
        (json!({"@base": "urn:ngsi-ld:"}), "urn:ngsi-ld:Vehicle:1", (true, true), (true, true)),
        (json!({"@base": "things/"}), "http://example.org/things/a", (true, true), (true, true)),
        (json!({"@base": null}), "http://example.org/a", (true, true), (true, true)),
        (
            json!({"urn": "http://example.org/urn#"}),
            "urn:ngsi-ld:Vehicle:1",
            (false, false),
            (false, false),
        ),
    ];
    for (context, id, whole, compact_iri) in cases {
        for (identifiers, (own, unchanged)) in [(IdentifierCompaction::Whole, whole), (IdentifierCompaction::CompactIri, compact_iri)] {
            let terms = terms_writing(&context, identifiers).await;
            let uri: Uri = id.parse().expect("a URI");
            let term: IriTerm = Term::Id(node_identifier(id));
            let compacted = terms.identifier(&term).map(|compacted| compacted.map(|text| text.to_string()));
            pretty_assertions::assert_eq!(terms.is_own_identifier_compaction(&uri), own, "{id} under {context}, {identifiers}");
            pretty_assertions::assert_eq!(
                compacted == Ok(Some(id.to_owned())),
                unchanged,
                "{id} under {context}, {identifiers}: {compacted:?}"
            );
        }
    }
}
