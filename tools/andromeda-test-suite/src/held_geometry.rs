//! Text of entities and entity fragments whose `GeoProperty` holds its geometry under a term of the body `@context`
//! that defines `hasValue` typed `@id`. The request reader holds such a value as written for the JSON-LD processor,
//! and the geometry is held to the position limit from its text before the processor expands it.

use crate::{
    generated_payload::{PayloadError, polygon},
    many_entries::{entity_text, member_text, with_context},
};
use strum::EnumIter;

/// The body `@context` defining `heldGeometry` for `hasValue` typed `@id`.
const CONTEXT: &str = r#"[{"heldGeometry":{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@type":"@id"}}]"#;

/// The type of the geometry held.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum HeldGeometry {
    /// A `MultiPoint`.
    MultiPoint,
    /// A `LineString`.
    LineString,
    /// A `Polygon` of one ring.
    Polygon,
}

impl HeldGeometry {
    /// The `GeoJSON` text of the geometry, holding `positions` positions.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadError`] when a closed ring cannot hold that many positions.
    pub fn geometry(self, positions: u64) -> Result<String, PayloadError> {
        let path = || {
            let positions = (0..positions)
                .map(|index| format!("[{},{}]", index % 180, index / 180 % 90))
                .collect::<Vec<_>>();
            format!("[{}]", positions.join(","))
        };
        match self {
            HeldGeometry::MultiPoint => Ok(format!(r#"{{"type":"MultiPoint","coordinates":{}}}"#, path())),
            HeldGeometry::LineString => Ok(format!(r#"{{"type":"LineString","coordinates":{}}}"#, path())),
            HeldGeometry::Polygon => polygon(positions),
        }
    }

    /// The text of an object holding, as `member`, a `GeoProperty` whose geometry of `positions` positions is held.
    fn member(self, member: &str, positions: u64) -> Result<String, PayloadError> {
        Ok(member_text(
            member,
            &format!(r#"{{"type":"GeoProperty","heldGeometry":{}}}"#, self.geometry(positions)?),
        ))
    }

    /// The text of an entity of `id` and `entity_type` whose `GeoProperty` `member` holds the geometry of `positions`
    /// positions, under the body `@context` defining the term it is held under.
    ///
    /// # Errors
    ///
    /// As [`HeldGeometry::geometry`].
    pub fn entity(self, id: &str, entity_type: &str, member: &str, positions: u64) -> Result<String, PayloadError> {
        Ok(with_context(CONTEXT, &entity_text(id, entity_type, &self.member(member, positions)?)))
    }

    /// The text of an entity fragment (the body of a merge) whose `GeoProperty` `member` holds the geometry of
    /// `positions` positions, under the body `@context` defining the term it is held under.
    ///
    /// # Errors
    ///
    /// As [`HeldGeometry::geometry`].
    pub fn fragment(self, member: &str, positions: u64) -> Result<String, PayloadError> {
        Ok(with_context(CONTEXT, &self.member(member, positions)?))
    }
}

#[cfg(test)]
mod tests {
    use crate::held_geometry::HeldGeometry;
    use googletest::prelude::*;
    use sonic_rs::{Array, JsonContainerTrait, JsonValueTrait, Object, Value};
    use strum::IntoEnumIterator;

    #[gtest]
    fn every_geometry_is_held_under_the_term_with_its_positions() -> Result<()> {
        for geometry in HeldGeometry::iter() {
            let entity: Value = sonic_rs::from_str(&geometry.entity("urn:ngsi-ld:Probe:1", "Probe", "zone", 8)?)?;
            let held = entity.get("zone").and_then(|zone| zone.get("heldGeometry"));
            let coordinates = held.and_then(|held| held.get("coordinates"));
            let positions = match geometry {
                HeldGeometry::Polygon => coordinates.and_then(|rings| rings.get(0)),
                HeldGeometry::MultiPoint | HeldGeometry::LineString => coordinates,
            };
            expect_that!(positions.and_then(Value::as_array).map(Array::len), some(eq(8)), "{geometry:?}");
            let fragment: Value = sonic_rs::from_str(&geometry.fragment("zone", 8)?)?;
            expect_that!(fragment.as_object().map(Object::len), some(eq(2)), "{geometry:?}");
        }
        Ok(())
    }
}
