//! Reading a compact `GeoJSON` geometry object straight from a deserializer.
//!
//! A `GeoProperty` value of a million positions would cost a JSON tree of a
//! million arrays and two million number tokens before a single position was
//! read. The object is read member by member instead, each member into what it
//! says, and the geometry is built from them once the object ends, with the one
//! validation and the one set of refusals every geometry path shares.
//!
//! A value that is no geometry is still read to its end, so the refusal is the
//! [`GeometryError`] naming what is wrong rather than a decoding failure, and a
//! caller decoding a larger document goes on reading it.
//!
//! The object's members are named as its [`MemberNaming`] says: a `GeoJSON`
//! text names each as written, and a geometry of an NGSI-LD document also
//! reads `@type` as its `type` and `@id` as its member `id` (ETSI GS CIM 009
//! v1.9.1 clause 4.4). Every reader of a geometry of a document takes it as
//! [`WrittenGeometry::into_typed`] gives it, which refuses any other JSON-LD
//! keyword the object holds, so a `GeoProperty` value and a registration's
//! geometry are refused alike.

use crate::{
    coordinate_tape::CoordinateTape,
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::GeometryPositionLimit,
    geometry_member_reading::{GeometryKeySeed, read_member},
    geometry_members::{ForeignMemberReading, GeometryMembers, JsonLdKeywordMember},
    member_naming::MemberNaming,
    typed_geometry_refusal::TypedGeometryRefusal,
};
use serde::de::{Deserialize, DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::fmt;

/// A compact `GeoJSON` geometry object as written: the geometry it reads as,
/// or why it reads as none, and the first member it carries named by a
/// JSON-LD keyword.
#[derive(Debug)]
pub struct WrittenGeometry {
    /// The geometry the object spells, or why it spells none.
    geometry: Result<Geometry, GeometryError>,
    /// The first member of the object named by a JSON-LD keyword, or none
    /// when no member is.
    json_ld_keyword: Option<JsonLdKeywordMember>,
}

impl WrittenGeometry {
    /// The geometry the object spells, with its `bbox` and its foreign
    /// members.
    ///
    /// # Errors
    ///
    /// Returns the [`GeometryError`] naming what the object lacks or misplaces,
    /// as [`Geometry::from_geojson_text`] gives for the same text.
    pub fn into_geometry(self) -> Result<Geometry, GeometryError> {
        self.geometry
    }

    /// Read a written `GeoJSON` text's geometry from `deserializer`, its
    /// members named as written and its foreign members passed over for a
    /// reader that wants the form alone.
    pub(crate) fn deserialize_without_foreign_members<'de, D: Deserializer<'de>>(deserializer: D) -> Result<WrittenGeometry, D::Error> {
        deserializer.deserialize_any(WrittenGeometryVisitor {
            foreign: ForeignMemberReading::Skipped,
            positions: None,
            naming: MemberNaming::GeoJson,
        })
    }

    /// The seed that reads a written geometry, its members named as `naming`
    /// says and its `coordinates` recorded no further than a geometry of
    /// `positions` positions can hold when there is such a limit.
    ///
    /// A geometry past the bound reads as a refused geometry, not a failure,
    /// and costs what the bound costs whatever the size of the value.
    #[must_use]
    pub const fn within(positions: Option<GeometryPositionLimit>, naming: MemberNaming) -> WrittenGeometrySeed {
        WrittenGeometrySeed { positions, naming }
    }

    /// The position limit the object's `coordinates` held more ordinates than,
    /// when they did.
    #[must_use]
    pub const fn exceeded_positions(&self) -> Option<GeometryPositionLimit> {
        match &self.geometry {
            Err(GeometryError::PositionLimit { limit }) => Some(*limit),
            Ok(_)
            | Err(
                GeometryError::Position { .. }
                | GeometryError::LineString { .. }
                | GeometryError::LinearRing { .. }
                | GeometryError::MixedArity { .. }
                | GeometryError::NotAnObject
                | GeometryError::EncodedNotJson(_)
                | GeometryError::MissingType
                | GeometryError::UnknownType(_)
                | GeometryError::MissingCoordinates
                | GeometryError::MissingGeometries
                | GeometryError::InvalidBbox(_)
                | GeometryError::NotAnArray { .. }
                | GeometryError::GeometryCollectionUnsupported
                | GeometryError::ForeignMember(_),
            ) => None,
        }
    }

    /// The typed geometry the object spells as a geometry of an NGSI-LD
    /// document.
    ///
    /// The typed geometry keeps the object's positions, its `bbox` and its
    /// foreign members (IETF RFC 7946 sections 5 and 6.1), so it renders again
    /// as it was written (ETSI GS CIM 009 v1.9.1 clause 4.6.4). Read under
    /// [`MemberNaming::NgsiLdDocument`], its `type` and `id` are read in the
    /// keyword spellings clause 4.4 lets a request write. Any other JSON-LD
    /// keyword is no `GeoJSON` member at all but JSON-LD a processor would act
    /// on (an `@context` there is one clause 5.5.7 refuses), so an object
    /// carrying one is refused before its geometry is looked at.
    ///
    /// # Errors
    ///
    /// Returns [`TypedGeometryRefusal::JsonLdKeyword`] naming the first member
    /// named by such a keyword, and otherwise the [`GeometryError`] of an
    /// object clause 4.7.1 refuses.
    pub fn into_typed(self) -> Result<Geometry, TypedGeometryRefusal> {
        match self.json_ld_keyword {
            Some(keyword) => Err(TypedGeometryRefusal::JsonLdKeyword { keyword }),
            None => Ok(self.geometry?),
        }
    }

    /// The written geometry `members` spell.
    fn of_members(mut members: GeometryMembers, positions: Option<GeometryPositionLimit>) -> WrittenGeometry {
        let json_ld_keyword = members.json_ld_keyword.take();
        let geometry = match positions {
            Some(limit) if members.coordinates.as_ref().is_some_and(CoordinateTape::overflowed) => Err(GeometryError::PositionLimit { limit }),
            Some(_) | None => members.into_geometry(),
        };
        WrittenGeometry { geometry, json_ld_keyword }
    }

    /// A written value that is no JSON object.
    const fn not_an_object() -> WrittenGeometry {
        WrittenGeometry {
            geometry: Err(GeometryError::NotAnObject),
            json_ld_keyword: None,
        }
    }
}

// Hand-written: the members are read into what they say rather than into a
// tree, and a value that is no geometry is a successful reading of a refused
// geometry, neither of which a derive expresses. A value read on its own is
// `GeoJSON`, its members named as written.
impl<'de> Deserialize<'de> for WrittenGeometry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<WrittenGeometry, D::Error> {
        WrittenGeometry::within(None, MemberNaming::GeoJson).deserialize(deserializer)
    }
}

/// Reads one written geometry with its foreign members, its members named as
/// its naming says and its `coordinates` recorded no further than the position
/// limit when there is one.
#[derive(Clone, Copy, Debug)]
pub struct WrittenGeometrySeed {
    /// The positions a geometry may hold, when `coordinates` is recorded only
    /// that far.
    positions: Option<GeometryPositionLimit>,
    /// How the members of the object are named.
    naming: MemberNaming,
}

impl<'de> DeserializeSeed<'de> for WrittenGeometrySeed {
    type Value = WrittenGeometry;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<WrittenGeometry, D::Error> {
        deserializer.deserialize_any(WrittenGeometryVisitor {
            foreign: ForeignMemberReading::Kept,
            positions: self.positions,
            naming: self.naming,
        })
    }
}

// Hand-written: decoded through the written geometry, without a JSON tree; a
// refused geometry fails the decoding with its `GeometryError`.
impl<'de> Deserialize<'de> for Geometry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Geometry, D::Error> {
        WrittenGeometry::deserialize(deserializer)?.into_geometry().map_err(DeserializeError::custom)
    }
}

/// Reads one written geometry.
#[derive(Clone, Copy, Debug)]
struct WrittenGeometryVisitor {
    /// Whether the foreign members the object carries are kept.
    foreign: ForeignMemberReading,
    /// The positions a geometry may hold, when `coordinates` is recorded only
    /// that far.
    positions: Option<GeometryPositionLimit>,
    /// How the members of the object are named.
    naming: MemberNaming,
}

impl<'de> Visitor<'de> for WrittenGeometryVisitor {
    type Value = WrittenGeometry;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a GeoJSON geometry object")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_i128<E: DeserializeError>(self, _value: i128) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_u128<E: DeserializeError>(self, _value: u128) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_str<E: DeserializeError>(self, _value: &str) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_none<E: DeserializeError>(self) -> Result<WrittenGeometry, E> {
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<WrittenGeometry, A::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(WrittenGeometry::not_an_object())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<WrittenGeometry, A::Error> {
        let mut members = GeometryMembers::default();
        let keys = GeometryKeySeed::new(self.naming, self.foreign);
        let Some(mut key) = map.next_key_seed(keys)? else {
            return Ok(WrittenGeometry::of_members(members, self.positions));
        };
        loop {
            read_member(&mut map, key, self.positions, &mut members)?;
            match map.next_key_seed(keys)? {
                Some(next) => key = next,
                None => return Ok(WrittenGeometry::of_members(members, self.positions)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        geojson::GeometryError,
        geometry::Geometry,
        geometry_census::GeometryPositionLimit,
        geometry_type::GeometryType,
        member_naming::MemberNaming,
        typed_geometry_refusal::TypedGeometryRefusal,
        written_geometry::WrittenGeometry,
    };
    use serde::de::DeserializeSeed;
    use sonic_rs::Value;
    use std::num::NonZeroUsize;

    /// Geometry texts covering every refusal and acceptance, written with
    /// their members in more than one order.
    const TEXTS: [&str; 33] = [
        r#"{"type": "Point", "coordinates": [1.0, 2.0]}"#,
        r#"{"coordinates": [1.0, 2.0, 3.5], "type": "Point"}"#,
        r#"{"type": "Point", "coordinates": [1.0, 2.0, 3.0, 4.0]}"#,
        r#"{"type": "Point", "coordinates": [1.0]}"#,
        r#"{"type": "Point", "coordinates": [181.0, 0.0]}"#,
        r#"{"type": "Point", "coordinates": [1e400, 0.0]}"#,
        r#"{"type": "Point", "coordinates": [14.550000000000000001, 46.05]}"#,
        r#"{"type": "MultiPoint", "coordinates": [[1.0, 2.0], [3.0, 4.0, 5.0]]}"#,
        r#"{"type": "MultiPoint", "coordinates": [[0.0, 0.0], "secret"]}"#,
        r#"{"type": "LineString", "coordinates": [[1.0, 2.0]]}"#,
        r#"{"coordinates": [[0, 0], [1, 1]], "type": "LineString", "bbox": [0, 0, 1, 1]}"#,
        r#"{"type": "MultiLineString", "coordinates": [[[0.0, 0.0], [1.0, 1.0]], []]}"#,
        r#"{"type": "Polygon", "coordinates": [[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 0.0]]]}"#,
        r#"{"type": "Polygon", "coordinates": [[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]]}"#,
        r#"{"type": "Polygon", "coordinates": []}"#,
        r#"{"type": "MultiPolygon", "coordinates": [[[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]], [[[5.0, 5.0], [6.0, 5.0], [5.0, 5.0]]]]}"#,
        r#"{"type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]], "bbox": [0.0, 0.0, 1.0, 1.0], "foreign": {"x": [1, 2]}}"#,
        r#"{"type": "Point", "coordinates": [1.0, 2.0], "bbox": "box"}"#,
        r#"{"type": "Point", "coordinates": [1.0, 2.0], "bbox": [1, "x"]}"#,
        r#"{"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2]}"#,
        r#"{"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 3]}"#,
        r#"{"type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2], "title": "x", "nested": {"a": [1, 2]}}"#,
        r#"{"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [1.0, 2.0]}]}"#,
        r#"{"type": "GeometryCollection"}"#,
        r#"{"type": "Nonsense", "coordinates": []}"#,
        r#"{"type": 7, "coordinates": [1, 2]}"#,
        r#"{"coordinates": [1, 2]}"#,
        r#"{"type": "Point"}"#,
        r#"{"type": "Point", "coordinates": "1,2"}"#,
        r#"{"type": "Point", "coordinates": [1, 2], "type": "LineString"}"#,
        r#""text""#,
        "[1, 2]",
        "{}",
    ];

    /// What a reading gave, rendered for comparison.
    fn outcome(geometry: Result<Geometry, GeometryError>) -> Result<Geometry, String> {
        geometry.map_err(|refusal| refusal.to_string())
    }

    /// The reading over a parsed tree agrees with the reading of its text, in
    /// what it accepts, its box and foreign members included, in what it
    /// refuses and why. A tree holds every number as a double, so a text with
    /// a number past every double has no tree.
    #[test]
    fn a_geometry_read_from_a_tree_reads_as_its_text_does() {
        for text in TEXTS.iter().filter(|text| !text.contains("1e400")) {
            let tree: Value = sonic_rs::from_str(text).expect("valid JSON");
            let from_tree = WrittenGeometry::deserialize_from(&tree);
            let from_text = sonic_rs::from_str::<WrittenGeometry>(text).expect("every value is read to its end");
            pretty_assertions::assert_eq!(outcome(from_tree.into_geometry()), outcome(from_text.into_geometry()), "{text}");
        }
    }

    /// IETF RFC 7946 sections 5 and 6.1: the box and the foreign members are
    /// kept.
    #[test]
    fn a_written_geometry_keeps_its_box_and_foreign_members() {
        let geometry = sonic_rs::from_str::<WrittenGeometry>(r#"{"title": "x", "type": "Point", "coordinates": [1, 2], "bbox": [1, 2, 1, 2], "z": 1}"#)
            .expect("read")
            .into_geometry()
            .expect("a geometry");
        let members = geometry.members().expect("members are kept");
        pretty_assertions::assert_eq!(members.bbox().map(|bbox| bbox.ordinates().collect::<Vec<_>>()), Some(vec![1.0, 2.0, 1.0, 2.0]));
        let foreign: Vec<(String, &str)> = members.foreign().iter().map(|(name, value)| (name.to_string(), value.text())).collect();
        pretty_assertions::assert_eq!(foreign, vec![("title".to_owned(), r#""x""#), ("z".to_owned(), "1")]);
    }

    /// IETF RFC 8259 section 7: a `type` written with an escape names the
    /// type its characters spell, a `type` that is no string names none, and
    /// a reading that passes over the foreign members still reports a
    /// keyword member.
    #[test]
    fn a_type_written_with_an_escape_names_the_type_it_spells() {
        let escaped = sonic_rs::from_str::<WrittenGeometry>(r#"{"type": "Po\u0069nt", "coordinates": [1, 2]}"#).expect("read");
        pretty_assertions::assert_eq!(
            escaped.into_geometry().map(|geometry| geometry.form().geometry_type()).ok(),
            Some(GeometryType::Point)
        );
        let unknown = sonic_rs::from_str::<WrittenGeometry>(r#"{"type": "Po\u0069", "coordinates": [1, 2]}"#).expect("read");
        assert!(matches!(unknown.into_geometry(), Err(GeometryError::UnknownType(_))));
        let numeric = sonic_rs::from_str::<WrittenGeometry>(r#"{"type": 7, "coordinates": [1, 2]}"#).expect("read");
        assert!(matches!(numeric.into_geometry(), Err(GeometryError::MissingType)));
        let text = r#"{"title": "x", "@context": {}, "type": "Point", "coordinates": [1, 2], "@id": "urn:a"}"#;
        let (geometry, keyword) = parts(WrittenGeometry::deserialize_without_foreign_members(&mut sonic_rs::Deserializer::from_str(text)).expect("read"));
        pretty_assertions::assert_eq!(keyword.as_deref(), Some("@context"));
        assert!(geometry.expect("a point").members().is_none());
    }

    /// The geometry `written` spells, or why it spells none, and the name of
    /// the first member it carries named by a JSON-LD keyword.
    fn parts(written: WrittenGeometry) -> (Result<Geometry, GeometryError>, Option<String>) {
        (
            written.geometry,
            written.json_ld_keyword.map(|keyword| AsRef::<str>::as_ref(&keyword).to_owned()),
        )
    }

    #[test]
    fn a_member_named_by_a_json_ld_keyword_is_reported() {
        let (geometry, keyword) =
            parts(sonic_rs::from_str::<WrittenGeometry>(r#"{"@context": {}, "type": "Point", "coordinates": [13.4, 52.5]}"#).expect("read"));
        pretty_assertions::assert_eq!(keyword.as_deref(), Some("@context"));
        let geometry = geometry.expect("the geometry itself is read");
        assert!(geometry.members().is_none(), "a keyword is never kept as a foreign member");
        let (_, keyword) = parts(sonic_rs::from_str::<WrittenGeometry>(r#"{"type": "Point", "coordinates": [13.4, 52.5], "title": "x"}"#).expect("read"));
        pretty_assertions::assert_eq!(keyword, None);
    }

    /// The written geometry the JSON text `text` holds, its members named as
    /// `naming` says.
    fn read_named(text: &str, naming: MemberNaming) -> WrittenGeometry {
        let mut reader = sonic_rs::Deserializer::from_str(text);
        WrittenGeometry::within(None, naming).deserialize(&mut reader).expect("read to its end")
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.4: a request may write `@type` for the
    /// Core term `type`, which a geometry of a document is written with; a
    /// `GeoJSON` text names the member as written (IETF RFC 7946 section 3).
    #[test]
    fn a_document_geometry_reads_its_type_written_as_the_keyword_spelling() {
        let text = r#"{"@type": "Point", "coordinates": [1, 2]}"#;
        let (geometry, keyword) = parts(read_named(text, MemberNaming::NgsiLdDocument));
        pretty_assertions::assert_eq!(keyword, None);
        pretty_assertions::assert_eq!(geometry.map(|geometry| geometry.form().geometry_type()).ok(), Some(GeometryType::Point));
        let (geometry, keyword) = parts(read_named(text, MemberNaming::GeoJson));
        pretty_assertions::assert_eq!(keyword.as_deref(), Some("@type"));
        assert!(matches!(geometry, Err(GeometryError::MissingType)));
    }

    /// Clause 4.4 with IETF RFC 7946 section 6.1: `@id` in a geometry of a
    /// document is the Core term `id`, a foreign member of the geometry.
    #[test]
    fn a_document_geometry_reads_the_keyword_spelling_of_id_as_its_foreign_member_id() {
        let text = r#"{"type": "Point", "coordinates": [1, 2], "@id": "urn:ngsi-ld:Geometry:1"}"#;
        let (geometry, keyword) = parts(read_named(text, MemberNaming::NgsiLdDocument));
        pretty_assertions::assert_eq!(keyword, None);
        let geometry = geometry.expect("a point");
        let foreign: Vec<(String, &str)> = geometry
            .members()
            .map_or_default(|members| members.foreign().iter().map(|(name, value)| (name.to_string(), value.text())).collect());
        pretty_assertions::assert_eq!(foreign, vec![("id".to_owned(), r#""urn:ngsi-ld:Geometry:1""#)]);
        let (geometry, keyword) = parts(read_named(text, MemberNaming::GeoJson));
        pretty_assertions::assert_eq!(keyword.as_deref(), Some("@id"));
        assert!(geometry.expect("a point").members().is_none());
    }

    /// Only `@type` and `@id` name members of a geometry of a document; the
    /// first other keyword is reported, beside either spelling of `type`.
    #[test]
    fn a_document_geometry_reports_any_other_keyword_by_name() {
        for (text, named) in [
            (r#"{"@type": "Point", "coordinates": [1, 2], "@value": 1}"#, "@value"),
            (r#"{"type": "Point", "coordinates": [1, 2], "@graph": []}"#, "@graph"),
        ] {
            let (_, keyword) = parts(read_named(text, MemberNaming::NgsiLdDocument));
            pretty_assertions::assert_eq!(keyword.as_deref(), Some(named), "{text}");
        }
    }

    /// A keyword member is written back escaped onto one line, whatever its
    /// name holds, so a refusal naming it stays one line of prose.
    #[test]
    fn a_keyword_member_is_written_back_escaped() {
        let keyword = read_named(r#"{"type": "Point", "coordinates": [1, 2], "@a'\nb": 1}"#, MemberNaming::NgsiLdDocument).json_ld_keyword;
        pretty_assertions::assert_eq!(keyword.map(|keyword| keyword.to_string()).as_deref(), Some(r"@a\'\nb"));
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.4: a document geometry is read as typed
    /// with its keyword spellings of `type` and `id`; any other keyword is
    /// refused by name before the geometry is looked at, and a geometry
    /// without one is refused for what it lacks.
    #[test]
    fn a_document_geometry_is_typed_unless_it_holds_another_keyword() {
        let typed = read_named(
            r#"{"@type": "Point", "coordinates": [1, 2], "@id": "urn:ngsi-ld:Geometry:1"}"#,
            MemberNaming::NgsiLdDocument,
        )
        .into_typed()
        .expect("a point");
        pretty_assertions::assert_eq!(typed.form().geometry_type(), GeometryType::Point);
        for (text, named) in [
            (r#"{"type": "Point", "coordinates": [1, 2], "@value": 1}"#, "@value"),
            (r#"{"@list": [1], "coordinates": [1, 2]}"#, "@list"),
        ] {
            let refusal = read_named(text, MemberNaming::NgsiLdDocument).into_typed().expect_err("a keyword is refused");
            let TypedGeometryRefusal::JsonLdKeyword { keyword } = refusal else {
                panic!("{text} is refused for its keyword, not {refusal:?}");
            };
            pretty_assertions::assert_eq!(AsRef::<str>::as_ref(&keyword), named, "{text}");
        }
        let refusal = read_named(r#"{"coordinates": [1, 2]}"#, MemberNaming::NgsiLdDocument)
            .into_typed()
            .expect_err("no type");
        assert!(matches!(refusal, TypedGeometryRefusal::Geometry(GeometryError::MissingType)), "{refusal:?}");
    }

    /// A refused geometry fails the decoding of a `Geometry` with the
    /// refusal's own words.
    #[test]
    fn deserialising_a_refused_geometry_fails_with_its_geometry_error() {
        let error = sonic_rs::from_str::<Geometry>(r#"{"type": "Point", "coordinates": [0.0, 91.0]}"#).expect_err("latitude 91");
        assert!(error.to_string().contains("latitude 91 is outside [-90, 90]"), "{error}");
        let error = sonic_rs::from_str::<Geometry>(r#"{"type": "Point", "coordinates": [0, 0], "bbox": [0, 0, 4]}"#).expect_err("three numbers");
        assert!(error.to_string().contains("RFC 7946 section 5"), "{error}");
    }

    /// A value that is no geometry is read to its end, so a document holding
    /// it goes on being read.
    #[test]
    fn a_value_that_is_no_geometry_is_read_to_its_end() {
        let read: Vec<WrittenGeometry> = sonic_rs::from_str(r#"[[1, [2]], {"a": {"b": 1}}, 7, {"type": "Point", "coordinates": [1, 2]}]"#).expect("read");
        let forms: Vec<bool> = read.into_iter().map(|written| written.into_geometry().is_ok()).collect();
        pretty_assertions::assert_eq!(forms, vec![false, false, false, true]);
    }

    fn limit(positions: usize) -> GeometryPositionLimit {
        GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"))
    }

    /// The written geometry the JSON text `text` holds, read under `limit`.
    fn read_within(text: &str, limit: GeometryPositionLimit) -> Result<WrittenGeometry, sonic_rs::Error> {
        let mut reader = sonic_rs::Deserializer::from_str(text);
        let written = WrittenGeometry::within(Some(limit), MemberNaming::GeoJson).deserialize(&mut reader)?;
        reader.end()?;
        Ok(written)
    }

    /// A geometry holding no more ordinates than the limit allows reads as it
    /// does unbounded.
    #[test]
    fn a_geometry_within_the_position_limit_reads_as_it_does_without_one() {
        let text = r#"{"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]}"#;
        let written = read_within(text, limit(5)).expect("read");
        assert!(written.exceeded_positions().is_none());
        pretty_assertions::assert_eq!(written.into_geometry().expect("a polygon").form().position_count().get(), 5);
    }

    /// A geometry with more ordinates than three per permitted position reads
    /// as past the limit, whatever its type or the order of its members, and
    /// the reading goes on to the end of the text.
    #[test]
    fn a_geometry_past_the_position_limit_reads_as_exceeding_it() {
        for text in [
            r#"{"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]}"#,
            r#"{"coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]], "type": "LineString", "foreign": 1}"#,
        ] {
            let written = read_within(text, limit(1)).expect("read to its end");
            pretty_assertions::assert_eq!(written.exceeded_positions(), Some(limit(1)), "{text}");
            assert!(matches!(written.into_geometry(), Err(GeometryError::PositionLimit { .. })), "{text}");
        }
    }

    /// A text that is no JSON is the reader's failure, not an oversized
    /// geometry.
    #[test]
    fn a_text_that_is_no_json_is_a_reading_failure_under_the_limit() {
        assert!(read_within(r#"{"type": "Point", "coordinates": [1, "#, limit(1)).is_err());
    }

    impl WrittenGeometry {
        /// The written geometry read from a parsed tree through serde.
        fn deserialize_from(tree: &Value) -> WrittenGeometry {
            serde::Deserialize::deserialize(tree).expect("a tree is read to its end")
        }
    }
}
