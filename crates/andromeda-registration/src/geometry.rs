//! The geometry members of a registration body.
//!
//! Table 5.2.9-1 types `location`, `observationSpace` and `operationSpace` of
//! a registration as a `GeoJSON` geometry (clause 4.7), not as the
//! `GeoProperty` an entity holds them as, so a member written as an attribute
//! is no geometry and is refused. Clause 4.7 governs them as it governs a
//! `GeoProperty` value, so each is read as a `GeoProperty` geometry is: as a
//! typed member of the document, under the aliases and containers of the
//! body's @context. The container of a term is undone only where the term
//! stands for a core term, so a foreign member (IETF RFC 7946 section 6.1)
//! keeps the shape it was written in whatever the container of its term. The
//! geometry's `type` and `id` are read in the keyword spellings clause 4.4
//! lets a request write, any other JSON-LD keyword it holds is refused by
//! name, and a member written twice reads as the one written last. A body read
//! within the position limit of a geometry records each geometry no further
//! than the limit, so a geometry past it costs what the limit costs whatever
//! its size, and the budget a geometry is admitted under (clause 6.3.2) is
//! checked on the geometry the body holds.

use crate::{csr_member::CsrMember, error::RegistrationError};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_geometry::{
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
    member_naming::MemberNaming,
    typed_geometry_refusal::TypedGeometryRefusal,
    written_geometry::WrittenGeometry,
};
use andromeda_ngsi_ld_number::json_value::value_census::{ValueCensusError, count_values_within};
use serde::{
    Deserialize,
    Deserializer,
    de::{DeserializeSeed, Error as DeserializeError},
};

/// A geometry member as a registration body writes it (Table 5.2.9-1), read
/// as a geometry of an NGSI-LD document.
///
/// The body hands the member over as a typed member, so its member names
/// arrive as the typed-member reading of the body's @context gives them, or
/// as written under the Core @context alone.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RegistrationGeometry {
    /// The geometry the member spells.
    Read(Geometry),
    /// A geometry holding more positions than the limit the body was read
    /// within, recorded no further than it and read into no geometry.
    PastLimit(GeometryPositionLimit),
}

impl RegistrationGeometry {
    /// The seed that reads a member, its `coordinates` recorded no further
    /// than a geometry of `positions` positions can hold when there is such a
    /// limit.
    pub(crate) const fn within(positions: Option<GeometryPositionLimit>) -> RegistrationGeometrySeed {
        RegistrationGeometrySeed { positions }
    }

    /// The geometry the member spells.
    ///
    /// # Errors
    ///
    /// Returns [`GeometryOverLimit::Positions`] for a geometry past the limit
    /// the body was read within, which holds no geometry.
    pub(crate) fn into_geometry(self) -> Result<Geometry, GeometryOverLimit> {
        match self {
            RegistrationGeometry::Read(geometry) => Ok(geometry),
            RegistrationGeometry::PastLimit(limit) => Err(GeometryOverLimit::Positions { limit }),
        }
    }
}

// Hand-written: a member read on its own, as a stored or test document is,
// has no position limit.
impl<'de> Deserialize<'de> for RegistrationGeometry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RegistrationGeometry, D::Error> {
        RegistrationGeometry::within(None).deserialize(deserializer)
    }
}

/// Reads one geometry member within its position limit when there is one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RegistrationGeometrySeed {
    /// The positions the geometry may hold, when its `coordinates` are
    /// recorded only that far.
    positions: Option<GeometryPositionLimit>,
}

// Hand-written: the member is read and refused as a geometry of an NGSI-LD
// document, which no derive expresses. A geometry past the position limit is
// held as such for the admission to refuse as "Request Entity too large"
// (clause 6.3.2). The keyword refusal comes first: a geometry both past the
// limit and holding a JSON-LD keyword is `BadRequestData` naming the keyword.
impl<'de> DeserializeSeed<'de> for RegistrationGeometrySeed {
    type Value = RegistrationGeometry;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<RegistrationGeometry, D::Error> {
        let written = WrittenGeometry::within(self.positions, MemberNaming::NgsiLdDocument).deserialize(deserializer)?;
        match written.into_typed() {
            Ok(geometry) => Ok(RegistrationGeometry::Read(geometry)),
            Err(TypedGeometryRefusal::Geometry(GeometryError::PositionLimit { limit })) => Ok(RegistrationGeometry::PastLimit(limit)),
            Err(refusal) => Err(DeserializeError::custom(refusal)),
        }
    }
}

/// Admit the geometries a registration body writes when each stays within
/// `limits` (clause 6.3.2: a written input larger than the broker processes is
/// "Request Entity too large").
///
/// A geometry is counted for the positions it holds and for the JSON values it
/// holds besides them: its `bbox` and the foreign members IETF RFC 7946 section
/// 6.1 allows. A geometry past the limit the body was read within holds more
/// positions than that limit.
///
/// # Errors
///
/// Returns [`RegistrationError::GeometryTooLarge`] naming the first member
/// whose geometry holds more positions, or more other values, than `limits`
/// admits.
pub(crate) fn admit_registration_geometries<'a>(
    members: impl IntoIterator<Item = (CsrMember, &'a RegistrationGeometry)>,
    limits: GeometryCensusLimits,
) -> Result<(), RegistrationError> {
    members.into_iter().try_for_each(|(member, written)| {
        let admitted = match written {
            RegistrationGeometry::Read(geometry) => admit_geometry(geometry, limits),
            RegistrationGeometry::PastLimit(read_within) => Err(limits.refusal_past(*read_within)),
        };
        admitted.map_err(|over| RegistrationError::GeometryTooLarge { member, over })
    })
}

/// Admit one geometry under `limits`.
fn admit_geometry(geometry: &Geometry, limits: GeometryCensusLimits) -> Result<(), GeometryOverLimit> {
    limits.admit_positions(geometry.form().position_count())?;
    let Some(members) = geometry.members() else {
        return Ok(());
    };
    let bbox = members.bbox().map_or(0, |bbox| 1 + bbox.ordinates().count());
    let mut values = bbox;
    for (_, foreign) in members.foreign().iter() {
        values = values.saturating_add(1).saturating_add(foreign_values(foreign, limits)?);
        if values > limits.values.get() {
            return Err(GeometryOverLimit::Values { limit: limits.values });
        }
    }
    Ok(())
}

/// The JSON values one foreign member holds, refused once it holds more than
/// the limit alone.
fn foreign_values(foreign: &JsonLiteral, limits: GeometryCensusLimits) -> Result<usize, GeometryOverLimit> {
    match count_values_within(foreign.text().as_bytes(), limits.values) {
        Ok(counted) => Ok(counted.get()),
        Err(ValueCensusError::OverLimit { limit }) => Err(GeometryOverLimit::Values { limit }),
        // A literal is admitted text, so the reader never refuses its syntax.
        Err(ValueCensusError::Syntax(_)) => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        csr_member::CsrMember,
        error::RegistrationError,
        geometry::{RegistrationGeometry, admit_registration_geometries},
    };
    use andromeda_ngsi_ld_geometry::{
        geometry::Geometry,
        geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
    };
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use serde::de::DeserializeSeed;
    use sonic_rs::json;
    use std::num::NonZeroUsize;

    /// The member `member` is, read without a limit.
    fn written(member: &sonic_rs::Value) -> RegistrationGeometry {
        sonic_rs::from_str::<RegistrationGeometry>(&member.to_string()).expect("a registration geometry")
    }

    /// The member `member` is, read from its text within a limit of
    /// `positions` positions.
    fn within(positions: usize, member: &sonic_rs::Value) -> Result<RegistrationGeometry, sonic_rs::Error> {
        let text = member.to_string();
        RegistrationGeometry::within(Some(limit(positions))).deserialize(&mut sonic_rs::Deserializer::from_str(&text))
    }

    fn limit(positions: usize) -> GeometryPositionLimit {
        GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"))
    }

    fn read(member: &sonic_rs::Value) -> Result<Geometry, sonic_rs::Error> {
        sonic_rs::from_str::<RegistrationGeometry>(&member.to_string()).map(|written| written.into_geometry().expect("a geometry read without a limit"))
    }

    fn limits(positions: usize, values: usize) -> GeometryCensusLimits {
        GeometryCensusLimits {
            positions: GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit")),
            values: JsonValueLimit::new(NonZeroUsize::new(values).expect("a positive limit")),
        }
    }

    #[test]
    fn a_geo_property_carrying_a_geometry_is_no_registration_geometry() {
        let input = json!({ "type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]} });
        assert!(read(&input).is_err());
    }

    #[test]
    fn raw_geojson_returns_as_is() {
        let input = json!({"type": "Point", "coordinates": [1, 2]});
        let geometry = read(&input).expect("decode");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&geometry)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialize"),
            input
        );
    }

    #[test]
    fn invalid_geometry_returns_error() {
        let input = json!({ "type": "Property", "value": {"type": "Point", "coordinates": [1, 2]} });
        assert!(read(&input).is_err());
    }

    /// A refused geometry names its own refusal, such as the position that lies
    /// off the CRS84 axes, as it does anywhere a geometry is read.
    #[test]
    fn a_refused_geometry_names_why() {
        let error = read(&json!({"type": "Point", "coordinates": [0, 91]})).expect_err("latitude 91");
        assert!(error.to_string().contains("latitude 91 is outside [-90, 90]"), "{error}");
    }

    /// Clause 4.7.2 admits a geometry as a string only for a `GeoProperty` the
    /// entity model reads; a registration holds the geometry object itself.
    #[test]
    fn a_geometry_written_as_a_string_is_no_registration_geometry() {
        let encoded = sonic_rs::Value::from(json!({"type": "Point", "coordinates": [1, 2]}).to_string().as_str());
        assert!(read(&encoded).is_err());
    }

    #[test]
    fn a_registration_location_past_the_position_budget_is_refused() {
        let line = written(&json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]}));
        let refused = admit_registration_geometries([(CsrMember::Location, &line)], limits(2, 20)).expect_err("three positions exceed two");
        assert!(
            matches!(
                refused,
                RegistrationError::GeometryTooLarge {
                    member: CsrMember::Location,
                    over: GeometryOverLimit::Positions { .. }
                }
            ),
            "{refused:?}"
        );
        let refused = admit_registration_geometries([(CsrMember::OperationSpace, &line)], limits(2, 20)).expect_err("a bare geometry is counted too");
        assert!(
            matches!(
                refused,
                RegistrationError::GeometryTooLarge {
                    member: CsrMember::OperationSpace,
                    ..
                }
            ),
            "{refused:?}"
        );
        let point = written(&json!({"type": "Point", "coordinates": [0, 0]}));
        assert!(admit_registration_geometries([(CsrMember::Location, &point)], limits(2, 20)).is_ok());
        assert!(admit_registration_geometries([], limits(2, 20)).is_ok());
    }

    /// IETF RFC 7946 section 6.1: the foreign members of a geometry cost the
    /// values they hold besides its positions.
    #[test]
    fn a_registration_geometry_past_the_value_budget_is_refused() {
        let padded = written(&json!({"type": "Point", "coordinates": [0, 0], "foreign": (0..40).collect::<Vec<u32>>()}));
        let refused = admit_registration_geometries([(CsrMember::Location, &padded)], limits(2, 20)).expect_err("forty values exceed twenty");
        assert!(
            matches!(
                refused,
                RegistrationError::GeometryTooLarge {
                    over: GeometryOverLimit::Values { .. },
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(admit_registration_geometries([(CsrMember::Location, &padded)], limits(2, 100)).is_ok());
    }

    /// Clause 6.3.2: read within a position limit, a geometry past it is
    /// recorded no further than the limit and read into no geometry; at the
    /// limit it reads as it does without one.
    #[test]
    fn a_registration_geometry_past_the_limit_it_is_read_within_holds_no_geometry() {
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]});
        pretty_assertions::assert_eq!(
            within(2, &line).expect("a geometry past the limit reads"),
            RegistrationGeometry::PastLimit(limit(2))
        );
        pretty_assertions::assert_eq!(within(3, &line).expect("a geometry at the limit reads"), written(&line));
    }

    /// A geometry both past the limit and holding a JSON-LD keyword is
    /// refused naming the keyword, as it is when read whole.
    #[test]
    fn a_keyword_is_refused_before_the_position_limit() {
        let keyed = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]], "@context": "https://example.org/context.jsonld"});
        let bounded = within(2, &keyed).expect_err("the keyword is refused");
        let whole = read(&keyed).expect_err("the keyword is refused");
        pretty_assertions::assert_eq!(bounded.to_string(), whole.to_string());
    }

    /// A geometry past the limit it was read within is too large for every
    /// limit, named by the smaller limit, which it is known to pass.
    #[test]
    fn a_registration_geometry_past_the_limit_is_refused_naming_the_smaller_limit() {
        for (read_within, admitted, named) in [(2, 5, 2), (5, 2, 2)] {
            let refused = admit_registration_geometries(
                [(CsrMember::ObservationSpace, &RegistrationGeometry::PastLimit(limit(read_within)))],
                limits(admitted, 20),
            )
            .expect_err("a geometry past its limit is too large");
            assert!(
                matches!(
                    refused,
                    RegistrationError::GeometryTooLarge {
                        member: CsrMember::ObservationSpace,
                        over: GeometryOverLimit::Positions { limit: at }
                    } if at == limit(named)
                ),
                "{refused:?}"
            );
        }
    }
}
