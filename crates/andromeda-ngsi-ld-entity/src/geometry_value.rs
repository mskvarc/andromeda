//! A `GeoJSON` geometry as the model holds it (clause 4.7): its positions, and
//! the members expansion keeps beside them.
//!
//! IETF RFC 7946 gives a geometry a `bbox` (section 5) and lets it carry
//! foreign members (section 6.1); clause 4.6.4 returns the content of a value
//! as provided. The normative core `@context` (Annex B) gives `bbox` a `@list`
//! term in the `GeoJSON` vocabulary, so the expanded node holds it as
//! `https://purl.org/geojson/vocab#bbox`; a foreign member has no core term and
//! expands, as the member of any node does, under the request's context
//! (clause 4.7.2: a geometry's JSON syntax "is only preserved in the regular
//! JSON-LD representation"). The model keeps both in their expanded form, as it
//! keeps the members of a structured Property value.
//!
//! A geometry's `id` is a foreign member to RFC 7946, but the core `@context`
//! maps `id` to `@id` (clause 4.4, Annex B), so expansion makes it the
//! identifier of the geometry node. The model keeps it beside the `bbox` and
//! the foreign members, as a structured value node keeps its `@id`, and
//! compaction writes it back as `id`.

use crate::{expanded_value::ExpandedValue, expanded_value_name::ExpandedValueName, node_id::NodeId};
use andromeda_ngsi_ld_geometry::{bounding_box::BoundingBox, form::GeometryForm};
use indexmap::IndexMap;

/// A geometry: its positions, and its identifier, `bbox` and foreign members
/// when any was written.
#[derive(Clone, Debug, PartialEq)]
pub struct GeometryValue {
    /// The positions, as written.
    form: GeometryForm,
    /// The members beside the positions; `None` for a geometry without them,
    /// which then holds one empty pointer for them.
    members: Option<Box<ExpandedGeoJsonMembers>>,
}

impl GeometryValue {
    /// A geometry of positions alone.
    #[must_use]
    pub const fn new(form: GeometryForm) -> GeometryValue {
        GeometryValue { form, members: None }
    }

    /// A geometry of `form` and the members written beside it.
    #[must_use]
    pub fn with_members(form: GeometryForm, members: Option<ExpandedGeoJsonMembers>) -> GeometryValue {
        GeometryValue {
            form,
            members: members.map(Box::new),
        }
    }

    /// The positions.
    #[must_use]
    pub const fn form(&self) -> &GeometryForm {
        &self.form
    }

    /// The members beside the positions, when any was written.
    #[must_use]
    pub fn members(&self) -> Option<&ExpandedGeoJsonMembers> {
        self.members.as_deref()
    }

    /// The positions and the members, apart.
    #[must_use]
    pub fn into_parts(self) -> (GeometryForm, Option<ExpandedGeoJsonMembers>) {
        (self.form, self.members.map(|members| *members))
    }
}

/// The identifier, the `bbox` and the foreign members of one geometry node,
/// the foreign members by expanded name.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpandedGeoJsonMembers {
    /// The node's `@id`, when the geometry was written with an `id`, an `@id`
    /// or a term its context aliases to `@id`.
    id: Option<NodeId>,
    /// The bounding box, when one was written.
    bbox: Option<BoundingBox>,
    /// The foreign members by expanded name, in the order they were read.
    foreign: IndexMap<ExpandedValueName, Vec<ExpandedValue>>,
}

impl ExpandedGeoJsonMembers {
    /// The members `id`, `bbox` and `foreign` make, or `None` when there is
    /// none of them.
    #[must_use]
    pub fn non_empty(
        id: Option<NodeId>,
        bbox: Option<BoundingBox>,
        foreign: IndexMap<ExpandedValueName, Vec<ExpandedValue>>,
    ) -> Option<ExpandedGeoJsonMembers> {
        (id.is_some() || bbox.is_some() || !foreign.is_empty()).then_some(ExpandedGeoJsonMembers { id, bbox, foreign })
    }

    /// The node's identifier, when one was written.
    #[must_use]
    pub const fn id(&self) -> Option<&NodeId> {
        self.id.as_ref()
    }

    /// The bounding box, when one was written.
    #[must_use]
    pub const fn bbox(&self) -> Option<&BoundingBox> {
        self.bbox.as_ref()
    }

    /// The foreign members by expanded name.
    #[must_use]
    pub const fn foreign(&self) -> &IndexMap<ExpandedValueName, Vec<ExpandedValue>> {
        &self.foreign
    }
}
