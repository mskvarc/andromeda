//! Compacting a geometry node of the `GeoJSON` vocabulary (clause 4.7).
//!
//! Expansion keeps a `GeoProperty` value as a node typed with its `GeoJSON`
//! geometry type, its `coordinates` a list of lists down to the ordinates.
//! Under the core context's `coordinates` term, whose container is `@list`,
//! compaction gives back the `GeoJSON` object: the type token and the nested
//! coordinate arrays. The walk writes that object from the positions directly.
//!
//! When the compact model reads the geometry as a typed `Geometry` anyway,
//! writing millions of positions only for them to be read back is waste: a
//! geometry whose compacted type is its own `GeoJSON` token is then kept as
//! the typed geometry it is (see [`Compacted::Geometry`]). Every other
//! geometry, and any geometry of a context that redefines `coordinates`, is
//! written in full: so is a geometry carrying an identifier (its node's `@id`,
//! written as `id`, clause 4.4), a `bbox` (IETF RFC 7946 section 5, written
//! under the core context's `bbox` `@list` term) or foreign members (section
//! 6.1, compacted as the members of any node), which the compact model then
//! reads back with them (clause 4.6.4).

use crate::{
    compacted::Compacted,
    compacted_object_builder::CompactedObjectBuilder,
    expanded_item::ExpandedItem,
    node_target::NodeTarget,
    reserved_terms::ReservedMember,
    selected_for::{Property, TypeName},
    selection::SelectedTerm,
    undecidable::Undecidable,
    value_shape::ValueShape,
    walk::Walk,
};
use andromeda_ngsi_ld_entity::{
    geometry_value::{ExpandedGeoJsonMembers, GeometryValue},
    value_mode::Stored,
};
use andromeda_ngsi_ld_geometry::{
    bounding_box::BoundingBox,
    form::{GeometryForm, PolygonRings},
    line_string_coordinates::LineStringCoordinates,
    linear_ring::LinearRing,
    position::Position,
};
use andromeda_ngsi_ld_number::float_spelling::canonical_float_text;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use jsonld::{ContainerKind, IriBuf, Value, compaction::ValueKind, object::Literal, syntax::NumberBuf};

impl Walk<'_> {
    /// Compact one geometry node.
    pub(crate) fn compact_geometry<'a>(&mut self, value: &'a GeometryValue) -> Result<Compacted<'a>, Undecidable> {
        let form = value.form();
        let coordinates = self.coordinates_key(form)?;
        let mut result = CompactedObjectBuilder::new();
        let geometry_type = self.terms.type_value(TypeName::Geometry(form.geometry_type()))?;
        let id = value.members().and_then(ExpandedGeoJsonMembers::id).map(NodeTarget::of_node_id);
        self.write_identity(&mut result, id.as_ref().map(NodeTarget::term), &[geometry_type])?;
        let Some(members) = value.members() else {
            if reads_as_geometry(&result, form) {
                return Ok(Compacted::Geometry(form));
            }
            result.insert(coordinates.key().clone(), self.coordinates(form, &coordinates)?);
            return Ok(Compacted::Object(result.finish()));
        };
        result.insert(coordinates.key().clone(), self.coordinates(form, &coordinates)?);
        if let Some(bbox) = members.bbox() {
            let (key, ordinates) = self.bounding_box(bbox)?;
            result.insert(key.key().clone(), ordinates);
        }
        for (name, values) in members.foreign() {
            let items: Vec<ExpandedItem<'a, Stored>> = ExpandedItem::of_values(values, self.terms)?;
            self.compact_property(&mut result, Property::Member(name.as_str()), &items)?;
        }
        Ok(Compacted::Object(result.finish()))
    }

    /// The ordinates of a `bbox`, each compacted under `bbox`, with the key
    /// they are written under, refusing a context in which `bbox` does not
    /// compact to the core context's `@list` term the walk writes the array
    /// for.
    fn bounding_box<'a>(&self, bbox: &BoundingBox) -> Result<(SelectedTerm, Compacted<'a>), Undecidable> {
        let items = [ValueKind::Literal { datatype: None }];
        let key = self.terms.select(Property::Reserved(ReservedMember::Bbox), ValueShape::List(&items))?;
        let key = core_list_term(key, compact_properties::BBOX)?;
        let ordinates = bbox
            .ordinates()
            .map(|ordinate| self.ordinate(ordinate, &key))
            .collect::<Result<_, _>>()
            .map(Compacted::Array)?;
        Ok((key, ordinates))
    }

    /// The key `coordinates` is written under, refusing a context in which it
    /// does not compact to the core context's `@list` term, whose arrays the
    /// walk writes.
    fn coordinates_key(&self, form: &GeometryForm) -> Result<SelectedTerm, Undecidable> {
        // The list hint reads only whether the items are value objects, which
        // the first item tells for all: ordinates for a Point, lists below.
        let item = match form {
            GeometryForm::Point(_) => ValueKind::Literal { datatype: None },
            GeometryForm::MultiPoint(_)
            | GeometryForm::LineString(_)
            | GeometryForm::MultiLineString(_)
            | GeometryForm::Polygon(_)
            | GeometryForm::MultiPolygon(_) => ValueKind::List(&[]),
        };
        let items = [item];
        let key = self.terms.select(Property::Reserved(ReservedMember::Coordinates), ValueShape::List(&items))?;
        core_list_term(key, compact_properties::COORDINATES)
    }

    /// The coordinate arrays of a geometry, each ordinate compacted under
    /// `key`, the `coordinates` key.
    fn coordinates<'a>(&self, form: &GeometryForm, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match form {
            GeometryForm::Point(position) => self.position(position, key),
            GeometryForm::MultiPoint(positions) => self.positions(positions, key),
            GeometryForm::LineString(line) => self.line(line, key),
            GeometryForm::MultiLineString(lines) => lines.iter().map(|line| self.line(line, key)).collect::<Result<_, _>>().map(Compacted::Array),
            GeometryForm::Polygon(rings) => self.rings(rings, key),
            GeometryForm::MultiPolygon(polygons) => polygons
                .iter()
                .map(|rings| self.rings(rings, key))
                .collect::<Result<_, _>>()
                .map(Compacted::Array),
        }
    }

    /// The rings of one Polygon.
    fn rings<'a>(&self, rings: &PolygonRings, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        rings
            .rings()
            .iter()
            .map(|ring| self.ring(ring, key))
            .collect::<Result<_, _>>()
            .map(Compacted::Array)
    }

    /// One ring.
    fn ring<'a>(&self, ring: &LinearRing, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        self.positions(ring.positions(), key)
    }

    /// One line.
    fn line<'a>(&self, line: &LineStringCoordinates, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        self.positions(line.positions(), key)
    }

    /// A run of positions.
    fn positions<'a>(&self, positions: &[Position], key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        positions
            .iter()
            .map(|position| self.position(position, key))
            .collect::<Result<_, _>>()
            .map(Compacted::Array)
    }

    /// One position: its two or three ordinates.
    fn position<'a>(&self, position: &Position, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        [Some(position.longitude()), Some(position.latitude()), position.altitude()]
            .into_iter()
            .flatten()
            .map(|ordinate| self.ordinate(ordinate, key))
            .collect::<Result<_, _>>()
            .map(Compacted::Array)
    }

    /// One ordinate, in the canonical spelling the codec stores it with,
    /// compacted under `key` as the number value object it is stored as:
    /// bare under the core context's `@list` term, which has no type mapping.
    fn ordinate<'a>(&self, ordinate: f64, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        let text = canonical_float_text(ordinate).map_err(|_| Undecidable::UnrepresentableValue)?;
        let number: NumberBuf = text.parse().map_err(|_| Undecidable::UnrepresentableValue)?;
        self.terms.value(&Value::Literal(Literal::Number(number), None::<IriBuf>), key)
    }
}

/// The selected key, when it is the core context's `@list` term `core`.
fn core_list_term(key: Option<SelectedTerm>, core: &str) -> Result<SelectedTerm, Undecidable> {
    match key {
        Some(key) if &**key.key() == core && key.container().contains(ContainerKind::List) => Ok(key),
        Some(_) | None => Err(Undecidable::GeometryTerms),
    }
}

/// Whether the compact model reads the geometry node whose type `result`
/// holds as a typed geometry: its type written under `type` as the `GeoJSON`
/// token of the geometry.
fn reads_as_geometry(result: &CompactedObjectBuilder<'_>, form: &GeometryForm) -> bool {
    let token = form.geometry_type().to_string();
    result
        .only_member()
        .is_some_and(|(name, value)| &**name == keyword::TYPE_ALIAS && value.as_str() == Some(token.as_str()))
}
