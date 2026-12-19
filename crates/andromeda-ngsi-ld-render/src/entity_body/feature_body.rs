//! The clause 4.5.16 `GeoJSON` envelope of a typed entity.
//!
//! Clause 4.5.16.2: a Feature carries the entity's `id` as its own, the
//! geometry clause 4.5.16.1 selects, and every other member of the entity,
//! `type` and the selected `GeoProperty` included, in its `properties`.
//! Clause 4.5.17 gives the simplified rendering the same envelope.

use crate::{
    contextual_body::open_object,
    entity_body::{
        feature_geometry::{FeatureGeometry, feature_geometry},
        typed_entity::{IdentifierMember, TypedEntity},
    },
    geometry_selection::GeometrySelection,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_linked_retrieval::keyword::Keyword;
use andromeda_ngsi_ld_vocabulary::{
    compact::{classes as compact_classes, properties as compact_properties},
    keyword,
};
use serde::{Serialize, Serializer, ser::SerializeMap};

/// One entity as a `GeoJSON` Feature.
#[derive(Debug)]
pub(crate) struct FeatureBody<'a> {
    /// The entity whose members become the Feature's `properties`.
    entity: TypedEntity<'a>,
    /// The geometry clause 4.5.16.1 selected.
    geometry: FeatureGeometry<'a>,
    /// The `@context` the Feature carries, when it is the whole body.
    context: Option<&'a JsonLiteral>,
}

impl<'a> FeatureBody<'a> {
    /// The Feature of `entity`, its geometry selected by `selection`.
    ///
    /// # Errors
    ///
    /// Returns the failure of rendering a selected member that is no plain
    /// `GeoProperty`.
    pub(crate) fn new(
        entity: &TypedEntity<'a>,
        selection: GeometrySelection<'_>,
        context: Option<&'a JsonLiteral>,
    ) -> Result<FeatureBody<'a>, sonic_rs::Error> {
        let properties = TypedEntity {
            identifier: IdentifierMember::Promoted,
            context: None,
            ..*entity
        };
        let geometry = feature_geometry(&properties, selection)?;
        Ok(FeatureBody {
            entity: properties,
            geometry,
            context,
        })
    }
}

impl Serialize for FeatureBody<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut feature = open_object(serializer, self.context, None)?;
        feature.serialize_entry(keyword::TYPE_ALIAS, compact_classes::FEATURE)?;
        feature.serialize_entry(compact_properties::GEOMETRY, &self.geometry)?;
        if self.entity.keeps(Keyword::Id) {
            feature.serialize_entry(keyword::ID_ALIAS, &self.entity.entity.id)?;
        }
        feature.serialize_entry(compact_properties::PROPERTIES, &self.entity)?;
        feature.end()
    }
}
