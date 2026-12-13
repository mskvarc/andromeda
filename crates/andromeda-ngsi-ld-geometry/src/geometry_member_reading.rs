//! Reading one member of a compact `GeoJSON` geometry object: its name into
//! the member it names, and its value into what that member says.
//!
//! `coordinates` and `bbox` go onto a [`CoordinateTape`] each, a foreign member
//! (IETF RFC 7946 section 6.1) into the JSON value it holds, `type` and
//! `geometries` into the shape of their value, read to its end. A name none of
//! the members RFC 7946 describes is named as [`MemberNaming`] says, which a
//! listed name never reaches, and is told apart as it is read: a foreign
//! member's name is kept only by a reading that keeps foreign members, and a
//! `type` string is matched against the geometry types where it is read.

use crate::{
    coordinate_tape::CoordinateTape,
    coordinate_tape_seed::CoordinateTapeSeed,
    foreign_members::{ForeignMemberName, ForeignMemberNameError},
    geometry_census::GeometryPositionLimit,
    geometry_member::GeometryMember,
    geometry_members::{ForeignMemberReading, GeometriesMember, GeometryMembers, JsonLdKeywordMember, TypeMember},
    member_naming::MemberNaming,
};
use andromeda_json_literal::{
    JsonLiteral,
    piece::{JsonKind, JsonPiece},
};
use andromeda_ngsi_ld_number::json_value::reader_tokens::deserialize_raw_value;
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{fmt, str::FromStr};

/// Read the value of the member `key` into `members`.
pub(crate) fn read_member<'de, A: MapAccess<'de>>(
    map: &mut A,
    key: GeometryKey,
    positions: Option<GeometryPositionLimit>,
    members: &mut GeometryMembers,
) -> Result<(), A::Error> {
    match key {
        GeometryKey::Type => {
            members.geometry_type = match map.next_value_seed(MemberShapeSeed)? {
                MemberShape::String(type_member) => type_member,
                MemberShape::Number | MemberShape::Array | MemberShape::Other => TypeMember::Missing,
            };
        }
        GeometryKey::Coordinates => members.coordinates = Some(read_tape(map, positions)?),
        GeometryKey::Bbox => members.bbox = Some(read_tape(map, None)?),
        GeometryKey::Geometries => {
            members.geometries = match map.next_value_seed(MemberShapeSeed)? {
                MemberShape::Array => GeometriesMember::Array,
                MemberShape::String(_) | MemberShape::Number | MemberShape::Other => GeometriesMember::Absent,
            };
        }
        GeometryKey::Foreign(name) => members.foreign.insert(name, map.next_value::<JsonLiteral>()?),
        GeometryKey::Passed => {
            map.next_value::<IgnoredAny>()?;
        }
        GeometryKey::Keyword(keyword) => {
            if members.json_ld_keyword.is_none() {
                members.json_ld_keyword = Some(keyword);
            }
            map.next_value::<IgnoredAny>()?;
        }
    }
    Ok(())
}

/// Record the value of the current member onto a tape.
fn read_tape<'de, A: MapAccess<'de>>(map: &mut A, positions: Option<GeometryPositionLimit>) -> Result<CoordinateTape, A::Error> {
    let mut tape = positions.map_or_else(CoordinateTape::default, CoordinateTape::within);
    map.next_value_seed(CoordinateTapeSeed::new(&mut tape))?;
    Ok(tape)
}

/// The member of a geometry object a member name names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GeometryKey {
    /// `type`.
    Type,
    /// `coordinates`.
    Coordinates,
    /// `bbox`.
    Bbox,
    /// `geometries`.
    Geometries,
    /// A foreign member, by the name it is read under, for a reading that
    /// keeps foreign members.
    Foreign(ForeignMemberName),
    /// A member passed over: a foreign member of a reading that keeps none.
    Passed,
    /// A member named by a JSON-LD keyword, by the name it is read under.
    Keyword(JsonLdKeywordMember),
}

impl GeometryKey {
    /// The key of the member named `name`, none of the members RFC 7946
    /// describes for a geometry object, in a reading that treats foreign
    /// members as `foreign` says. A name is copied only to be kept: as a
    /// foreign member the reading keeps, or as a keyword member.
    pub(crate) fn unlisted(name: &str, foreign: ForeignMemberReading) -> GeometryKey {
        let refusal = match foreign {
            ForeignMemberReading::Kept => match ForeignMemberName::try_from(name) {
                Ok(name) => return GeometryKey::Foreign(name),
                Err(refusal) => Some(refusal),
            },
            ForeignMemberReading::Skipped => ForeignMemberName::refusal(name),
        };
        match refusal {
            Some(ForeignMemberNameError::Keyword) => GeometryKey::Keyword(JsonLdKeywordMember::new(Box::from(name))),
            Some(ForeignMemberNameError::GeoJsonMember) | None => GeometryKey::Passed,
        }
    }
}

/// Reads one member name of a geometry object, named as `naming` says.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GeometryKeySeed {
    /// How a name none of the members RFC 7946 describes is named.
    naming: MemberNaming,
    /// Whether the reading keeps the foreign members.
    foreign: ForeignMemberReading,
}

impl GeometryKeySeed {
    /// The seed reading a member name as `naming` names it, in a reading that
    /// treats foreign members as `foreign` says.
    pub(crate) const fn new(naming: MemberNaming, foreign: ForeignMemberReading) -> GeometryKeySeed {
        GeometryKeySeed { naming, foreign }
    }
}

impl<'de> DeserializeSeed<'de> for GeometryKeySeed {
    type Value = GeometryKey;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<GeometryKey, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for GeometryKeySeed {
    type Value = GeometryKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a member name")
    }

    fn visit_str<E: DeserializeError>(self, name: &str) -> Result<GeometryKey, E> {
        Ok(match GeometryMember::from_str(name) {
            Ok(GeometryMember::Type) => GeometryKey::Type,
            Ok(GeometryMember::Coordinates) => GeometryKey::Coordinates,
            Ok(GeometryMember::Bbox) => GeometryKey::Bbox,
            Ok(GeometryMember::Geometries) => GeometryKey::Geometries,
            Err(_) => self.naming.unlisted_member(name, self.foreign),
        })
    }
}

/// What a member value is, as far as a geometry object's `type` and
/// `geometries` ask.
#[derive(Debug)]
enum MemberShape {
    /// A string, and what it says as a `type` member.
    String(TypeMember),
    /// A number.
    Number,
    /// An array.
    Array,
    /// A boolean, null, or an object.
    Other,
}

impl MemberShape {
    /// The shape of `written`, a value as written.
    fn of_written(written: JsonPiece<'_>) -> MemberShape {
        match written.kind() {
            JsonKind::String => written.as_str().map_or(MemberShape::Other, |text| MemberShape::String(TypeMember::of(&text))),
            JsonKind::Number => MemberShape::Number,
            JsonKind::Array => MemberShape::Array,
            JsonKind::Null | JsonKind::Boolean | JsonKind::Object => MemberShape::Other,
        }
    }
}

/// Reads one member value into its [`MemberShape`], to its end: from its text
/// when the JSON reader hands it over as written, so a number is a number
/// whatever its spelling, and value by value from any other deserializer.
#[derive(Clone, Copy, Debug)]
struct MemberShapeSeed;

impl<'de> DeserializeSeed<'de> for MemberShapeSeed {
    type Value = MemberShape;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<MemberShape, D::Error> {
        deserialize_raw_value(deserializer, self)
    }
}

impl<'de> Visitor<'de> for MemberShapeSeed {
    type Value = MemberShape;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_borrowed_str<E: DeserializeError>(self, written: &'de str) -> Result<MemberShape, E> {
        Ok(MemberShape::of_written(JsonPiece::new(written)))
    }

    fn visit_str<E: DeserializeError>(self, written: &str) -> Result<MemberShape, E> {
        Ok(MemberShape::of_written(JsonPiece::new(written)))
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<MemberShape, D::Error> {
        deserializer.deserialize_any(ValueShape)
    }
}

/// Reads one member value handed over value by value into its
/// [`MemberShape`], to its end.
#[derive(Clone, Copy, Debug)]
struct ValueShape;

impl<'de> Visitor<'de> for ValueShape {
    type Value = MemberShape;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<MemberShape, E> {
        Ok(MemberShape::Other)
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<MemberShape, E> {
        Ok(MemberShape::Number)
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<MemberShape, E> {
        Ok(MemberShape::Number)
    }

    fn visit_i128<E: DeserializeError>(self, _value: i128) -> Result<MemberShape, E> {
        Ok(MemberShape::Number)
    }

    fn visit_u128<E: DeserializeError>(self, _value: u128) -> Result<MemberShape, E> {
        Ok(MemberShape::Number)
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<MemberShape, E> {
        Ok(MemberShape::Number)
    }

    fn visit_str<E: DeserializeError>(self, value: &str) -> Result<MemberShape, E> {
        Ok(MemberShape::String(TypeMember::of(value)))
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<MemberShape, E> {
        Ok(MemberShape::Other)
    }

    fn visit_none<E: DeserializeError>(self) -> Result<MemberShape, E> {
        Ok(MemberShape::Other)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<MemberShape, A::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(MemberShape::Array)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<MemberShape, A::Error> {
        while members.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(MemberShape::Other)
    }
}
