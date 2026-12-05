//! The stored `@context`s a JSON literal or a Core String is read under (clause 5.5.7): one the term walk decides
//! alone, and one for each feature that sends a whole Entity through the JSON-LD processor, an `@index` or `@nest` term
//! for an Attribute of the Entity and a term for `GeoJSON` `coordinates` other than the Core `@list` term.
//!
//! Every document is added through Add @context (clause 6.29.3.1) and named by its served URL. Each term and Attribute
//! the documents name carries the test's namespace, so a document never reaches another test's Entities.

use crate::{
    broker::BrokerClient,
    core_context::under_inline_context,
    hosted_context::HostedContext,
    namespace::{Namespace, NamespaceError},
};
use googletest::prelude::*;
use iri_rs::{Iri, iri};
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType},
};

/// The default-context namespace an Attribute name expands into under the Core `@context`.
const DEFAULT_CONTEXT: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/default-context/");

/// The expanded name of `hasValue`.
const HAS_VALUE: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasValue");

/// The expanded name of `hasJSON`.
const HAS_JSON: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/hasJSON");

/// The expanded name of the `GeoJSON` `coordinates` member.
const COORDINATES: Iri<&str> = iri!("https://purl.org/geojson/vocab#coordinates");

/// Which `@context` a read names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The Core `@context` alone.
    Core,
    /// Only the terms of [`Terms`], so the walk compacts every Entity itself.
    Walk,
    /// The terms of [`Terms`] and an `@index` container on a term for an Attribute the Entity carries.
    Index,
    /// The terms of [`Terms`] and an `@nest` target on a term for an Attribute the Entity carries.
    Nest,
    /// The terms of [`Terms`] and an `@nest` target on the term for the Attribute that holds the literal, so the
    /// Attribute itself is what sends an Entity, or the touched part of one, to the processor.
    NestedLiteral,
    /// The terms of [`Terms`] and a `@list` term for `GeoJSON` `coordinates` other than the Core one.
    Coordinates,
}

/// The terms a stored `@context` defines beside what its [`Route`] adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terms {
    /// None.
    None,
    /// `settings`, typed `@json`, for a member of a structured Property value.
    Settings,
    /// `settings`, typed `@json` with an `@set` container.
    SettingsSet,
    /// `v`, an alias of `hasValue` typed `@json`.
    HasValue,
    /// `p`, an alias of `hasJSON`, and `v`, an alias of `hasValue`, each typed `@json` with an `@set` container.
    SetAliases,
    /// The default language `fr`.
    Language,
    /// The default base direction `rtl`.
    Direction,
    /// The default language `fr` and `val`, an alias of `@value`.
    LanguageValueAlias,
}

impl Route {
    /// The routes that send an Entity through the processor.
    pub const PROCESSOR: [Route; 3] = [Route::Index, Route::Nest, Route::Coordinates];

    /// The document of the route, `None` for the Core `@context` alone.
    fn document(self, namespace: &Namespace, terms: Terms) -> Result<Option<String>, NamespaceError> {
        let other = namespace.suffixed("other");
        let literal = namespace.suffixed("literal");
        let own = match terms {
            Terms::None => String::new(),
            Terms::Settings => format!(r#""settings": {{"@id": "{}", "@type": "@json"}}"#, namespace.expanded_term("settings")?),
            Terms::SettingsSet => format!(
                r#""settings": {{"@id": "{}", "@type": "@json", "@container": "@set"}}"#,
                namespace.expanded_term("settings")?
            ),
            Terms::HasValue => format!(r#""v": {{"@id": "{HAS_VALUE}", "@type": "@json"}}"#),
            Terms::SetAliases => format!(
                r#""p": {{"@id": "{HAS_JSON}", "@type": "@json", "@container": "@set"}}, "v": {{"@id": "{HAS_VALUE}", "@type": "@json", "@container": "@set"}}"#
            ),
            Terms::Language => r#""@language": "fr""#.to_owned(),
            Terms::Direction => r#""@direction": "rtl""#.to_owned(),
            Terms::LanguageValueAlias => r#""@language": "fr", "val": "@value""#.to_owned(),
        };
        let feature = match self {
            Route::Core => return Ok(None),
            Route::Walk => String::new(),
            Route::Index => format!(r#""{other}": {{"@id": "{DEFAULT_CONTEXT}{other}", "@container": "@index"}}"#),
            Route::Nest => format!(r#""n": "@nest", "{other}": {{"@id": "{DEFAULT_CONTEXT}{other}", "@nest": "n"}}"#),
            Route::NestedLiteral => format!(r#""n": "@nest", "{literal}": {{"@id": "{DEFAULT_CONTEXT}{literal}", "@nest": "n"}}"#),
            Route::Coordinates => format!(r#""c": {{"@id": "{COORDINATES}", "@container": "@list"}}"#),
        };
        let members = [own, feature].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join(", ");
        Ok(Some(format!("{{{members}}}")))
    }
}

/// A client of `broker` writing every body as `application/ld+json` under the document of `route` with `terms` followed
/// by the core `@context`, both carried in the body.
///
/// # Errors
///
/// Fails when the route is [`Route::Core`], which has no document, or when the client refuses the `@context`.
pub fn writer(broker: &BrokerClient, namespace: &Namespace, route: Route, terms: Terms) -> Result<BrokerClient> {
    let text = route.document(namespace, terms)?.or_fail()?;
    Ok(under_inline_context(broker, &text)?)
}

/// Stores the document of `route` with `terms` on `broker`, in the client's tenant, and names it.
///
/// # Errors
///
/// Fails when the route is [`Route::Core`], which has no document, or when the broker refuses the document.
pub async fn stored_context(broker: &BrokerClient, namespace: &Namespace, route: Route, terms: Terms) -> Result<HostedContext> {
    let text = route.document(namespace, terms)?.or_fail()?;
    let context = Context::Single(ContextEntry::Inline(text.parse::<InlineContext>()?));
    Ok(HostedContext::add(broker, &context).await?)
}

/// A client of `broker` that asks for `application/json` under the `@context` of `route`: the Core `@context` for
/// [`Route::Core`], otherwise a stored document linked by its URL.
///
/// # Errors
///
/// Fails when the broker refuses the document.
pub async fn reader(broker: &BrokerClient, namespace: &Namespace, route: Route, terms: Terms) -> Result<BrokerClient> {
    let json = Accept::new(NgsiLdMediaType::Json);
    if route == Route::Core {
        return Ok(broker.with_accept(json));
    }
    let stored = stored_context(broker, namespace, route, terms).await?;
    Ok(broker.with_context(Context::Single(stored.entry()?))?.with_accept(json))
}

#[cfg(test)]
mod tests {
    use crate::{
        json_literal_contexts::{Route, Terms},
        namespace::Namespace,
    };
    use googletest::prelude::*;

    #[gtest]
    fn the_core_route_has_no_document() -> Result<()> {
        verify_that!(Route::Core.document(&Namespace::fresh(), Terms::Settings)?, none())
    }

    #[gtest]
    fn a_processor_route_adds_its_feature_to_the_terms() -> Result<()> {
        let namespace = Namespace::fresh();
        let nest = Route::Nest.document(&namespace, Terms::Settings)?.or_fail()?;
        expect_that!(nest, contains_substring(r#""n": "@nest""#));
        let walk = Route::Walk.document(&namespace, Terms::None)?.or_fail()?;
        verify_that!(walk, eq("{}"))
    }
}
