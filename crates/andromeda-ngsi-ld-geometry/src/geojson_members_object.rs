//! The `bbox` and the foreign members of a geometry (IETF RFC 7946 sections 5
//! and 6.1) as a JSON object of their own: the members its geometry object
//! holds beside `type` and `coordinates`, named and written as the geometry
//! object writes them.
//!
//! A store that keeps the positions of a geometry in a form of its own keeps
//! these members beside them in this object, so the geometry reads back as it
//! was written (ETSI GS CIM 009 v1.9.1 clause 4.6.4). The object holds at least
//! one member: a geometry without a `bbox` and foreign members has no object.

use crate::{
    bounding_box::{BoundingBox, BoundingBoxError},
    geojson_members::GeoJsonMembers,
    geometry_member::GeometryMember,
    geometry_member_reading::{GeometryKey, GeometryKeySeed, read_member},
    geometry_members::GeometryMembers,
    geometry_writer::write_members,
    member_naming::MemberNaming,
};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{Error as DeserializeError, MapAccess, Visitor},
    ser::SerializeMap,
};
use std::fmt;
use thiserror::Error;

/// Why a JSON object is no object of the `bbox` and the foreign members of a
/// geometry.
#[derive(Clone, Copy, Debug, Error, PartialEq)]
enum GeoJsonMembersError {
    /// The object holds a member RFC 7946 describes for the geometry object
    /// itself rather than one kept beside its positions.
    #[error("the members kept beside a geometry's positions hold its member '{}'", .0.as_str())]
    GeometryMember(GeometryMember),
    /// The object holds a member named by a JSON-LD keyword, which no
    /// geometry holds.
    #[error("the members kept beside a geometry's positions hold a member named by a JSON-LD keyword")]
    JsonLdKeyword,
    /// The object holds neither a `bbox` nor a foreign member.
    #[error("the members kept beside a geometry's positions hold neither a 'bbox' nor a foreign member")]
    Empty,
    /// The `bbox` is no RFC 7946 bounding box.
    #[error(transparent)]
    Bbox(#[from] BoundingBoxError),
}

// Hand-written: the members are written as entries of the object a geometry
// writes them into, which no derive over the fields spells.
impl Serialize for GeoJsonMembers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut object = serializer.serialize_map(Some(self.count()))?;
        write_members(&mut object, self)?;
        object.end()
    }
}

// Hand-written: each member is read as a geometry object reads it, a `bbox`
// into the box it spells and any other name into a foreign member, and a
// member of the geometry object itself refuses the object.
impl<'de> Deserialize<'de> for GeoJsonMembers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<GeoJsonMembers, D::Error> {
        deserializer.deserialize_map(GeoJsonMembersVisitor)
    }
}

/// Reads the object of the `bbox` and the foreign members of a geometry.
struct GeoJsonMembersVisitor;

impl<'de> Visitor<'de> for GeoJsonMembersVisitor {
    type Value = GeoJsonMembers;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the bbox and the foreign members of a GeoJSON geometry")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<GeoJsonMembers, A::Error> {
        let mut members = GeometryMembers::default();
        while let Some(key) = map.next_key_seed(GeometryKeySeed::new(MemberNaming::GeoJson))? {
            let member = match key {
                GeometryKey::Type => Some(GeometryMember::Type),
                GeometryKey::Coordinates => Some(GeometryMember::Coordinates),
                GeometryKey::Geometries => Some(GeometryMember::Geometries),
                GeometryKey::Bbox | GeometryKey::Foreign(_) | GeometryKey::Passed | GeometryKey::Keyword(_) => None,
            };
            if let Some(member) = member {
                return Err(A::Error::custom(GeoJsonMembersError::GeometryMember(member)));
            }
            read_member(&mut map, key, None, &mut members)?;
        }
        if members.json_ld_keyword.is_some() {
            return Err(A::Error::custom(GeoJsonMembersError::JsonLdKeyword));
        }
        let bbox = members
            .bbox
            .as_ref()
            .map(BoundingBox::of_tape)
            .transpose()
            .map_err(|refusal| A::Error::custom(GeoJsonMembersError::Bbox(refusal)))?;
        GeoJsonMembers::non_empty(bbox, members.foreign).ok_or_else(|| A::Error::custom(GeoJsonMembersError::Empty))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        bounding_box::BoundingBoxError,
        geojson_members::GeoJsonMembers,
        geojson_members_object::GeoJsonMembersError,
        geometry_member::GeometryMember,
        written_geometry::WrittenGeometry,
    };

    /// The members of the geometry `written`.
    fn members_of(written: &str) -> GeoJsonMembers {
        WrittenGeometry::from_encoded(written, None)
            .and_then(WrittenGeometry::into_geometry)
            .expect("a valid geometry")
            .members()
            .cloned()
            .expect("the geometry has members")
    }

    /// IETF RFC 7946 sections 5 and 6.1: the object holds the `bbox` and the
    /// foreign members as the geometry object writes them, and reads back as
    /// the members it was written from.
    #[test]
    fn the_members_are_written_as_the_geometry_writes_them_and_read_back() {
        let members = members_of(r#"{"type": "Point", "coordinates": [1, 2], "bbox": [1.0, 2, 1, 2], "title": "depot", "tags": ["a"], "id": {"b": 1}}"#);

        let written = sonic_rs::to_string(&members).expect("the members write");

        pretty_assertions::assert_eq!(written, r#"{"bbox":[1,2,1,2],"id":{"b":1},"tags":["a"],"title":"depot"}"#);
        pretty_assertions::assert_eq!(sonic_rs::from_str::<GeoJsonMembers>(&written).expect("the members read"), members);
    }

    /// A geometry with only a `bbox`, or only a foreign member, writes only
    /// that member.
    #[test]
    fn a_box_alone_and_a_foreign_member_alone_each_read_back() {
        for (geometry, written) in [
            (
                r#"{"type": "Point", "coordinates": [1, 2, 3], "bbox": [1, 2, 3, 1, 2, 3]}"#,
                r#"{"bbox":[1,2,3,1,2,3]}"#,
            ),
            (r#"{"type": "Point", "coordinates": [1, 2], "title": null}"#, r#"{"title":null}"#),
        ] {
            let members = members_of(geometry);
            pretty_assertions::assert_eq!(sonic_rs::to_string(&members).expect("the members write"), written, "{geometry}");
            pretty_assertions::assert_eq!(sonic_rs::from_str::<GeoJsonMembers>(written).expect("the members read"), members, "{geometry}");
        }
    }

    /// An object that holds a member of the geometry object itself, a
    /// JSON-LD keyword, no member at all or a `bbox` RFC 7946 refuses is no
    /// object of members.
    #[test]
    fn an_object_holding_a_member_of_the_geometry_or_nothing_is_refused() {
        for (written, refusal) in [
            (r#"{"type": "Point"}"#, GeoJsonMembersError::GeometryMember(GeometryMember::Type)),
            (
                r#"{"title": "depot", "coordinates": [1, 2]}"#,
                GeoJsonMembersError::GeometryMember(GeometryMember::Coordinates),
            ),
            (r#"{"geometries": []}"#, GeoJsonMembersError::GeometryMember(GeometryMember::Geometries)),
            (r#"{"@context": "https://example.org/context.jsonld"}"#, GeoJsonMembersError::JsonLdKeyword),
            ("{}", GeoJsonMembersError::Empty),
            (r#"{"bbox": [1, 2]}"#, GeoJsonMembersError::Bbox(BoundingBoxError::Length { members: 2 })),
        ] {
            let error = sonic_rs::from_str::<GeoJsonMembers>(written).expect_err("the object is refused");
            assert!(error.to_string().contains(&refusal.to_string()), "{written}: {error}");
        }
    }
}
