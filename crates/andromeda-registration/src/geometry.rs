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
//!
//! Clause 4.7.2 lets a geometry of an NGSI-LD document be written as the JSON
//! string encoding it, bare or as a value object (JSON-LD 1.1 section 9.5), and
//! makes no exception for a registration. Such a string is one spelling of the
//! geometry: it is read by the reading a `GeoProperty` value's string is read
//! by, and held as the geometry object it encodes, its `bbox`, foreign members
//! and `id` included, so nothing after the body tells it from the object. The
//! NGSI-LD Null, a string too, deletes the member in either form (clause
//! 4.5.0).

use crate::{csr_member::CsrMember, error::RegistrationError, value_object_watch::ValueObjectWatch};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_geometry::{
    geojson::GeometryError,
    geometry::Geometry,
    geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
    member_naming::MemberNaming,
    typed_geometry_refusal::TypedGeometryRefusal,
    written_geometry::WrittenGeometry,
};
use andromeda_ngsi_ld_model::{attribute::geo_property_value::GeoPropertyValue, clearable::Clearable};
use andromeda_ngsi_ld_number::json_value::value_census::{ValueCensusError, count_values_within};
use andromeda_ngsi_ld_representation::string_literal::{StringForm, ValueObjectReading};
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer};
use std::fmt;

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

/// Reads one geometry member within its position limit when there is one:
/// the NGSI-LD Null, or a geometry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RegistrationGeometrySeed {
    /// The positions the geometry may hold, when its `coordinates` are
    /// recorded only that far.
    positions: Option<GeometryPositionLimit>,
}

impl<'de> DeserializeSeed<'de> for RegistrationGeometrySeed {
    type Value = Clearable<RegistrationGeometry>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Clearable<RegistrationGeometry>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl RegistrationGeometrySeed {
    /// The member a string written in `form` is: the NGSI-LD Null, or the
    /// geometry its text encodes, read as the string of a `GeoProperty` value
    /// is.
    fn string<E: DeserializeError>(self, text: &str, form: StringForm) -> Result<Clearable<RegistrationGeometry>, E> {
        match GeoPropertyValue::from_string(text, form, self.positions) {
            Ok(GeoPropertyValue::Geometry(geometry)) => Ok(Clearable::Set(RegistrationGeometry::Read(geometry))),
            Ok(GeoPropertyValue::Oversized(limit)) => Ok(Clearable::Set(RegistrationGeometry::PastLimit(limit))),
            Ok(GeoPropertyValue::Null(_)) => Ok(Clearable::NgsiLdNull),
            Err(refusal) => Err(E::custom(refusal)),
        }
    }
}

/// The member a geometry object is. A geometry past the position limit is
/// held as such for the admission to refuse as "Request Entity too large"
/// (clause 6.3.2). The keyword refusal comes first: a geometry both past the
/// limit and holding a JSON-LD keyword is `BadRequestData` naming the keyword.
fn object<E: DeserializeError>(written: WrittenGeometry) -> Result<Clearable<RegistrationGeometry>, E> {
    match written.into_typed() {
        Ok(geometry) => Ok(Clearable::Set(RegistrationGeometry::Read(geometry))),
        Err(TypedGeometryRefusal::Geometry(GeometryError::PositionLimit { limit })) => Ok(Clearable::Set(RegistrationGeometry::PastLimit(limit))),
        Err(refusal) => Err(E::custom(refusal)),
    }
}

/// The refusal of a member that is neither a string nor an object.
fn not_an_object<E: DeserializeError>() -> Result<Clearable<RegistrationGeometry>, E> {
    Err(E::custom(TypedGeometryRefusal::Geometry(GeometryError::NotAnObject)))
}

// Hand-written: a member is a string or an object, and an object is told to be
// a value object only once its members are read, which no derive expresses.
impl<'de> Visitor<'de> for RegistrationGeometrySeed {
    type Value = Clearable<RegistrationGeometry>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a GeoJSON geometry object, or the JSON string encoding one")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<Clearable<RegistrationGeometry>, E> {
        self.string(text, StringForm::Bare)
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<Clearable<RegistrationGeometry>, A::Error> {
        let mut value_object = ValueObjectReading::default();
        let written = WrittenGeometry::within(self.positions, MemberNaming::NgsiLdDocument)
            .deserialize(MapAccessDeserializer::new(ValueObjectWatch::new(members, &mut value_object)))?;
        match value_object.finish() {
            Ok(Some(text)) => self.string(&text, StringForm::ValueObject),
            Ok(None) => object(written),
            Err(fault) => Err(A::Error::custom(fault)),
        }
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<Clearable<RegistrationGeometry>, E> {
        not_an_object()
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<Clearable<RegistrationGeometry>, E> {
        not_an_object()
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<Clearable<RegistrationGeometry>, E> {
        not_an_object()
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<Clearable<RegistrationGeometry>, E> {
        not_an_object()
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<Clearable<RegistrationGeometry>, E> {
        not_an_object()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, _elements: A) -> Result<Clearable<RegistrationGeometry>, A::Error> {
        not_an_object()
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
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::{
        geometry::Geometry,
        geometry_census::{GeometryCensusLimits, GeometryOverLimit, GeometryPositionLimit},
        member_naming::MemberNaming,
        written_geometry::WrittenGeometry,
    };
    use andromeda_ngsi_ld_model::{attribute::geo_property_value::GeoPropertyValue, clearable::Clearable};
    use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, value_census::JsonValueLimit};
    use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
    use serde::de::DeserializeSeed;
    use sonic_rs::{Value, json};
    use std::num::NonZeroUsize;

    /// The member `member` is, read from its text within `positions` when
    /// there is a limit.
    fn member(positions: Option<GeometryPositionLimit>, member: &Value) -> Result<Clearable<RegistrationGeometry>, sonic_rs::Error> {
        let text = member.to_string();
        RegistrationGeometry::within(positions).deserialize(&mut sonic_rs::Deserializer::from_str(&text))
    }

    /// The member `member` is, read without a limit.
    fn written(member: &Value) -> RegistrationGeometry {
        self::member(None, member)
            .expect("a registration geometry")
            .into_created()
            .expect("a geometry, not the Null")
    }

    /// The member `member` is, read from its text within a limit of
    /// `positions` positions.
    fn within(positions: usize, member: &Value) -> Result<RegistrationGeometry, sonic_rs::Error> {
        self::member(Some(limit(positions)), member).map(|read| read.into_created().expect("a geometry, not the Null"))
    }

    fn limit(positions: usize) -> GeometryPositionLimit {
        GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"))
    }

    fn read(member: &Value) -> Result<Geometry, sonic_rs::Error> {
        self::member(None, member).map(|read| {
            read.into_created()
                .expect("a geometry, not the Null")
                .into_geometry()
                .expect("a geometry read without a limit")
        })
    }

    /// The JSON `geometry` renders as.
    fn rendered(geometry: &Geometry) -> Value {
        sonic_rs::to_string(geometry)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the geometry renders")
    }

    /// `text` with every position a reader gives, ` at line L column C`, cut
    /// out: a refusal raised while a document is read carries the position in
    /// the document, and one raised inside a string the position in the
    /// string.
    fn unpositioned(text: &str) -> String {
        let mut parts = text.split(" at line ");
        let first = parts.next().unwrap_or_default().to_owned();
        parts.fold(first, |kept, part| {
            let after = part
                .split_once(" column ")
                .map_or(part, |(_, column)| column.trim_start_matches(|c: char| c.is_ascii_digit()));
            kept + after
        })
    }

    /// The refusal `value` gets as the value of a `GeoProperty`, read under
    /// the Core @context.
    fn geo_property_refusal(value: &Value) -> String {
        let text = RawJson::validated(value.to_string()).expect("the fixture is JSON");
        let refusal = GeoPropertyValue::from_node(ContextReading::keyword_spellings().read(text.piece())).expect_err("the value is refused");
        unpositioned(&refusal.to_string())
    }

    /// The text of the refusal `member` gets as a registration geometry.
    fn refusal(member: &Value) -> String {
        let error = self::member(None, member).expect_err("the member is refused");
        unpositioned(&JsonErrorText::new(&error).to_string())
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
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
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

    /// A Polygon with a `bbox`, a string, an object and an array foreign
    /// member and an `id`.
    fn gate() -> Value {
        json!({
            "type": "Polygon",
            "coordinates": [[[13.3, 52.4], [13.5, 52.4], [13.5, 52.6], [13.3, 52.6], [13.3, 52.4]]],
            "bbox": [13.3, 52.4, 13.5, 52.6],
            "title": "gate",
            "survey": {"by": "drone"},
            "tags": ["north", "gate"],
            "id": "urn:ngsi-ld:Geometry:gate"
        })
    }

    /// ETSI GS CIM 009 v1.9.1 clause 4.7.2 with Table 5.2.9-1 and IETF RFC
    /// 7946 sections 5 and 6.1: a registration geometry written as the JSON
    /// string encoding it, bare or as a value object with or without a
    /// language or a direction, is the geometry the object reads as, `bbox`,
    /// foreign members and `id` included, and renders as that object.
    #[test]
    fn a_geometry_written_as_a_string_reads_as_the_geometry_object_it_encodes() {
        let object = gate();
        let expected = read(&object).expect("the object reads");
        pretty_assertions::assert_eq!(rendered(&expected), object);
        let text = object.to_string();
        for written in [
            json!(text),
            json!({"@value": text}),
            json!({"@value": text, "@language": "fr"}),
            json!({"@direction": "rtl", "@value": text}),
        ] {
            let read = read(&written).expect("the string reads");
            pretty_assertions::assert_eq!(read, expected, "{written}");
            pretty_assertions::assert_eq!(rendered(&read), object, "{written}");
        }
    }

    /// Clauses 4.5.0 and 5.5.8: the NGSI-LD Null, bare or as a value object,
    /// is the deletion of the member.
    #[test]
    fn the_ngsi_ld_null_in_either_form_reads_as_the_deletion() {
        for written in [json!("urn:ngsi-ld:null"), json!({"@value": "urn:ngsi-ld:null"})] {
            assert!(member(None, &written).expect("the Null reads").is_ngsi_ld_null(), "{written}");
        }
    }

    /// Clause 4.7.2 accepts the string "if and only if" it parses into a JSON
    /// object that is an RFC 7946 geometry clause 4.7.1 admits, and a
    /// registration refuses one as a `GeoProperty` value refuses it.
    #[test]
    fn a_string_that_encodes_no_admitted_geometry_is_refused_as_a_geo_property_value_is() {
        for text in [
            "POINT(1 2)".to_owned(),
            "[1, 2]".to_owned(),
            json!({"coordinates": [1, 2]}).to_string(),
            json!({"type": "Point", "coordinates": [0, 91]}).to_string(),
            json!({"type": "GeometryCollection", "geometries": [{"type": "Point", "coordinates": [1, 2]}]}).to_string(),
            json!({"type": "Point", "coordinates": [1, 2], "@id": "urn:ngsi-ld:Geometry:1"}).to_string(),
            r#"{"type":"Point","coordinates":[1,2],"x":1,"x":2}"#.to_owned(),
        ] {
            for written in [json!(text), json!({"@value": text})] {
                pretty_assertions::assert_eq!(refusal(&written), geo_property_refusal(&written), "{written}");
            }
        }
    }

    /// JSON-LD 1.1 section 9.5 makes an object holding `@value` a value
    /// object whatever else it holds, so one holding no string, or holding a
    /// member a value object does not, is refused as a value object, as a
    /// `GeoProperty` value is. An object holding a language or a direction
    /// but no `@value` is a geometry, refused for the keyword it holds.
    #[test]
    fn an_object_holding_value_is_refused_as_a_value_object_as_a_geo_property_value_is() {
        for written in [
            json!({"@value": 1}),
            json!({"@value": "urn:ngsi-ld:null", "@language": 7}),
            json!({"type": "Point", "coordinates": [1, 2], "@value": "x"}),
        ] {
            pretty_assertions::assert_eq!(refusal(&written), geo_property_refusal(&written), "{written}");
        }
        let tagged = json!({"@language": "fr", "type": "Point", "coordinates": [1, 2]});
        let text = tagged.to_string();
        let mut reader = sonic_rs::Deserializer::from_str(&text);
        let as_object = WrittenGeometry::within(None, MemberNaming::NgsiLdDocument)
            .deserialize(&mut reader)
            .expect("read to its end")
            .into_typed()
            .expect_err("the keyword is refused");
        pretty_assertions::assert_eq!(refusal(&tagged), as_object.to_string());
    }

    /// Clause 6.3.2: a string past the position limit is read no further than
    /// the limit, as the object is; within the limit it reads as its
    /// geometry.
    #[test]
    fn a_string_past_the_position_limit_reads_as_past_the_limit_as_the_object_does() {
        let line = json!({"type": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2], [3, 3]]});
        let text = line.to_string();
        let object = written(&line);
        for spelled in [line, json!(text), json!({"@value": text})] {
            pretty_assertions::assert_eq!(
                within(3, &spelled).expect("past the limit reads"),
                RegistrationGeometry::PastLimit(limit(3)),
                "{spelled}"
            );
            pretty_assertions::assert_eq!(within(4, &spelled).expect("within the limit reads"), object, "{spelled}");
        }
    }

    /// A value neither an object nor a string is no geometry.
    #[test]
    fn a_value_neither_an_object_nor_a_string_is_refused() {
        for written in [json!(1), json!(true), json!([1, 2]), Value::new_null()] {
            assert!(member(None, &written).is_err(), "{written}");
        }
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
