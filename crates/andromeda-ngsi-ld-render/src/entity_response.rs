//! The response pipeline for typed entities: the body written straight from
//! the typed [`Entity`] into whatever the HTTP binding writes the response
//! into.
//!
//! Every stage is applied while each member is written: the clause 4.5
//! representation, the clause 4.15 negotiation, the clause 4.21 structural
//! rule, the clause 4.5.23 inline join, the presentation-boundary URI decoding,
//! the clause 4.3.6.8 version fallback a `Prefer: ngsi-ld=<version>` asks for,
//! the clause 6.3.6 `@context` member and the clause 4.5.16 `GeoJSON` envelope.
//! No document of the entity is built beside the body. A collection of
//! entities is written as a page (see [`crate::entity_page`]).

use crate::{
    context::ResponseContext,
    entity_body::{
        feature_body::FeatureBody,
        member_walk::MemberWalk,
        typed_entity::{IdentifierMember, TypedEntity},
    },
    error::{RenderError, RenderedShape},
    geometry_selection::GeometrySelection,
    response::{ResponseHead, ResponseRenderer},
    structural_projection::StructuralProjection,
    version::{adaptation::VersionAdaptation, adapted_payload::AdaptedPayload, fallback::VersionFallback},
    whole_body::write_whole_body,
};
use andromeda_http_headers::{language::LanguageFilter, media_type::ResponseMediaType};
use andromeda_json_literal::JsonLiteral;
use andromeda_linked_retrieval::{
    narrowing::member::MemberRule,
    plan::{FlatEntity, InlineCursor},
    typed::TypedEntities,
};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use std::io::Write;

/// One entity of an entity response, with the clause 4.21 structural rule
/// that governs it.
///
/// The rule travels with each entity because a clause 4.5.23 flat join puts
/// entities governed by different lists into one collection: the request's own
/// for the entities it matched, the list in force of each Linked Entity for
/// the Linked Entities (clause 5.7.1.5).
#[derive(Debug, Clone, Copy)]
pub struct EntityBody<'a> {
    /// The entity, in the attribute names its representation uses.
    entity: &'a Entity,
    /// The clause 4.21 rule over `id`, `type` and `scope`, if any.
    projection: Option<StructuralProjection<'a>>,
    /// The rule a flat Linked Entity's members are written by, if it narrows
    /// anything.
    narrowing: Option<MemberRule<'a>>,
    /// Where the inline join its Relationships nest their targets by starts,
    /// if any.
    join: Option<InlineCursor<'a, TypedEntities>>,
}

impl<'a> EntityBody<'a> {
    /// The entity, narrowed by `projection`.
    #[must_use]
    pub const fn new(entity: &'a Entity, projection: Option<StructuralProjection<'a>>) -> EntityBody<'a> {
        EntityBody {
            entity,
            projection,
            narrowing: None,
            join: None,
        }
    }

    /// One Linked Entity a flat join appends, written by the rule its first
    /// encounter decided (clause 4.5.23.3).
    #[must_use]
    pub const fn linked(linked: &FlatEntity<'a, TypedEntities>) -> EntityBody<'a> {
        EntityBody {
            entity: linked.node,
            projection: None,
            narrowing: linked.rule.restricting(),
            join: None,
        }
    }

    /// The entity, its Relationships nesting the Linked Entities the inline
    /// plan's cursor answers (clause 4.5.23.2).
    #[must_use]
    pub const fn with_inline_join(self, join: InlineCursor<'a, TypedEntities>) -> EntityBody<'a> {
        EntityBody { join: Some(join), ..self }
    }
}

/// How every entity of one response is written, once the response's
/// configuration is known.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EntityPresentation<'a> {
    /// The clause 4.5 representation.
    format: ResponseFormat,
    /// The clause 4.5.16.1 rule a `GeoJSON` geometry is selected by.
    pub(crate) selection: GeometrySelection<'a>,
    /// The clause 4.15 `lang` filter, if the request sent one.
    language_filter: Option<&'a LanguageFilter>,
    /// The clause 4.3.6.8 fallback to an older version, if one was asked for.
    fallback: Option<VersionFallback>,
}

/// `body` written under `presentation`, carrying no `@context` member.
pub(crate) const fn typed<'a>(presentation: EntityPresentation<'a>, body: EntityBody<'a>) -> TypedEntity<'a> {
    TypedEntity {
        entity: body.entity,
        format: presentation.format,
        walk: MemberWalk::new(presentation.language_filter, presentation.fallback),
        projection: body.projection,
        identifier: IdentifierMember::Written,
        context: None,
        stamped: None,
        join: body.join,
        narrowing: body.narrowing,
        changes: None,
    }
}

/// A renderer taken apart into what every entity is written under, the
/// `@context` the body embeds and the head of the response.
#[derive(Debug)]
pub(crate) struct EntityRendering<'a> {
    /// How each entity is written.
    pub(crate) presentation: EntityPresentation<'a>,
    /// The `@context` the body embeds, if it carries one.
    pub(crate) context: Option<JsonLiteral>,
    /// What the response says about itself beside its body.
    pub(crate) head: ResponseHead,
}

impl<'a> EntityRendering<'a> {
    /// `renderer` taken apart for entities negotiated against
    /// `language_filter`.
    pub(crate) fn of(renderer: ResponseRenderer<'a>, language_filter: Option<&'a LanguageFilter>) -> EntityRendering<'a> {
        let (version_adaptation, fallback) = match renderer.requested_version {
            None => (VersionAdaptation::None, None),
            Some(target) => (VersionAdaptation::requested(target), VersionFallback::new(target, AdaptedPayload::Entity)),
        };
        let (context, context_link) = match renderer.context {
            ResponseContext::Body(context) => (Some(context), None),
            ResponseContext::Link(target) => (None, Some(target)),
            ResponseContext::Absent => (None, None),
        };
        EntityRendering {
            presentation: EntityPresentation {
                format: renderer.format,
                selection: renderer.geometry_selection,
                language_filter,
                fallback,
            },
            context,
            head: ResponseHead {
                context_link,
                media_type: renderer.media_type,
                version_adaptation,
            },
        }
    }
}

/// What an entity response answers with.
#[derive(Debug)]
pub enum EntityPayload<'a> {
    /// One entity (clause 6.5.3.1).
    Single(EntityBody<'a>),
}

/// A renderer with its typed entity attached, ready to write.
#[derive(Debug)]
pub struct ReadyEntityResponse<'a> {
    /// The configuration the entity was attached to.
    renderer: ResponseRenderer<'a>,
    /// What is being answered.
    payload: EntityPayload<'a>,
    /// The clause 4.15 `lang` filter, if the request sent one.
    language_filter: Option<&'a LanguageFilter>,
}

impl<'a> ReadyEntityResponse<'a> {
    /// The entity `payload`, to be written under `renderer`'s configuration.
    pub(crate) const fn new(
        renderer: ResponseRenderer<'a>,
        payload: EntityPayload<'a>,
        language_filter: Option<&'a LanguageFilter>,
    ) -> ReadyEntityResponse<'a> {
        ReadyEntityResponse {
            renderer,
            payload,
            language_filter,
        }
    }
}

impl ReadyEntityResponse<'_> {
    /// Write the response body into `writer` and say how the response
    /// carrying it is written.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError::Serialization`] when the body cannot be
    /// serialised and [`RenderError::Write`] when `writer` fails.
    pub fn render_into<W: Write>(self, writer: W) -> Result<ResponseHead, RenderError> {
        let EntityRendering { presentation, context, head } = EntityRendering::of(self.renderer, self.language_filter);
        let EntityPayload::Single(body) = self.payload;
        let entity = typed(presentation, body);
        match head.media_type {
            ResponseMediaType::Json | ResponseMediaType::JsonLd => write_whole_body(
                writer,
                &TypedEntity {
                    context: context.as_ref(),
                    ..entity
                },
                RenderedShape::Entity,
            ),
            ResponseMediaType::GeoJson => FeatureBody::new(&entity, presentation.selection, context.as_ref())
                .map_err(|error| RenderError::serialization(RenderedShape::GeoJsonFeature, error))
                .and_then(|feature| write_whole_body(writer, &feature, RenderedShape::GeoJsonFeature)),
        }?;
        Ok(head)
    }
}
