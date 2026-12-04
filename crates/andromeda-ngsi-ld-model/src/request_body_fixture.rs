//! Request bodies of a chosen size, for the tests that count what admitting,
//! reading and expanding an Entity body costs.
//!
//! The Entity body holds Properties each carrying `observedAt`, `unitCode` and
//! `datasetId` (clauses 4.5.1 and 4.5.5), written under the Core @context or
//! under a user @context that gives the term of the first Property an `@set`
//! container (clause 5.5.7, JSON-LD 1.1 section 4.6). The Polygon body holds
//! one closed ring (IETF RFC 7946 section 3.1.6) spelled with fractional
//! ordinates, with trailing zeros or with integral ones, and the `JsonProperty` body a `json` value nesting
//! four levels deep (clause 4.5.24).

use andromeda_json_literal::literal_fixture::nested_json;
use andromeda_ngsi_ld_representation::{
    container_terms::{ContainerTerms, TermContainer},
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
};
use std::fmt::{Error as FormatError, Write};

/// The user @context the Entity body may carry: the term of the first
/// Property, `a0`, is given an `@set` container.
pub const USER_CONTEXT: &str = r#"{"a0":{"@id":"https://example.org/a0","@container":"@set"}}"#;

/// The @context an Entity body is written under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyContext {
    /// The Core @context alone: the body carries no `@context` member.
    Core,
    /// [`USER_CONTEXT`], carried as the body's `@context` member.
    User,
}

/// How the ordinates of a Polygon are spelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrdinateSpelling {
    /// Every ordinate with six fraction digits, as `[13.000042,52.000294]`.
    Fractional,
    /// Six fraction digits, the second ordinate of each position with a
    /// trailing zero, as `[13.000042,52.0002940]`: a spelling the canonical
    /// number drops a digit of.
    TrailingZero,
    /// Every ordinate an integer, as `[42,24]`.
    Integral,
}

/// The terms [`USER_CONTEXT`] gives a reader of the body: the keyword
/// spellings, and `a0` read without its `@set` container.
#[must_use]
pub fn user_context_terms() -> ContextTerms {
    let mut containers = ContainerTerms::none();
    containers.contain("a0", TermContainer::Set);
    ContextTerms::new(CoreTermAliases::keyword_spellings().clone(), containers, ExpansionKeyTerms::core().clone())
}

/// A creation body of one Entity holding `attributes` Properties `a0`,
/// `a1`, and so on, each with `observedAt`, `unitCode` and `datasetId`,
/// written under `context`.
///
/// # Errors
///
/// Returns the formatter's failure, which writing into a `String` never
/// gives.
pub fn entity_body(attributes: usize, context: BodyContext) -> Result<String, FormatError> {
    let mut text = String::with_capacity(attributes * 160 + 128);
    text.push_str(r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle""#);
    for attribute in 0..attributes {
        write!(
            text,
            r#","a{attribute}":{{"type":"Property","value":{attribute}.5,"observedAt":"2026-01-01T00:00:00Z","unitCode":"CEL","datasetId":"urn:ngsi-ld:Dataset:{attribute}"}}"#
        )?;
    }
    match context {
        BodyContext::Core => {}
        BodyContext::User => write!(text, r#","@context":{USER_CONTEXT}"#)?,
    }
    text.push('}');
    Ok(text)
}

/// A creation body of one Entity whose `location` `GeoProperty` is a Polygon of
/// one closed ring of `positions` positions of two ordinates each,
/// `positions` at least 4, spelled as `spelling` says.
///
/// # Errors
///
/// Returns the formatter's failure, which writing into a `String` never
/// gives.
pub fn polygon_body(positions: usize, spelling: OrdinateSpelling) -> Result<String, FormatError> {
    let mut text = String::with_capacity(positions * 24 + 256);
    text.push_str(r#"{"id":"urn:ngsi-ld:Area:1","type":"Area","location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[["#);
    for position in 0..positions {
        if position > 0 {
            text.push(',');
        }
        // The ring closes on its first position.
        let step = if position + 1 == positions { 0 } else { position };
        match spelling {
            OrdinateSpelling::Fractional => write!(text, "[13.{:06},52.{:06}]", step % 1_000_000, (step * 7) % 1_000_000)?,
            OrdinateSpelling::TrailingZero => write!(text, "[13.{:06},52.{:06}0]", step % 1_000_000, (step * 7) % 1_000_000)?,
            OrdinateSpelling::Integral => write!(text, "[{},{}]", step % 180, (step * 7) % 90)?,
        }
    }
    text.push_str("]]}}}");
    Ok(text)
}

/// A creation body of one Entity whose `data` `JsonProperty` holds the `json`
/// value of `values` values nesting four levels deep, `values` a multiple of
/// 100.
///
/// # Errors
///
/// Returns the formatter's failure, which writing into a `String` never
/// gives.
pub fn json_property_body(values: usize) -> Result<String, FormatError> {
    let json = nested_json(values)?;
    let mut text = String::with_capacity(json.len() + 128);
    write!(
        text,
        r#"{{"id":"urn:ngsi-ld:Document:1","type":"Document","data":{{"type":"JsonProperty","json":{json}}}}}"#
    )?;
    Ok(text)
}
