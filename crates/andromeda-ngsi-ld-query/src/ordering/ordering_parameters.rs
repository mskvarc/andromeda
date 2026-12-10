//! The complete ordering definition carried by a clause-5.2.23 `Query` or a clause 6.4.3.2 query string.

use crate::{
    comma_separated_list::{ListedMemberKind, listed_values},
    defined_token::deserialize_optional_token,
    ordering::{
        icu_collation::IcuCollation,
        ordering_error::OrderingError,
        ordering_geometry::{OrderingGeometry, OrderingReference},
        written_ordering_term::WrittenOrderingTerm,
    },
    request_coordinates,
};
use andromeda_ngsi_ld_geometry::{
    geometry_type::GeometryType,
    query_coordinates::{QueryCoordinates, WrittenCoordinates},
};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeserializeError};
use typed_builder::TypedBuilder;

/// Parameters that order entity results (ETSI GS CIM 009 v1.9.1 clause 5.2.43).
#[derive(Debug, Clone, Default, PartialEq, Serialize, TypedBuilder)]
#[serde(rename_all = "camelCase")]
#[builder(field_defaults(default = Default::default()))]
pub struct OrderingParameters {
    /// ICU collation applied to string-valued ordering members.
    #[serde(default)]
    pub collation: Option<IcuCollation>,
    /// Reference geometry used by distance ordering terms.
    #[serde(flatten, default)]
    pub geometry: Option<OrderingReference>,
    /// Members and directions that define the result order.
    #[serde(rename = "orderBy", default)]
    pub order_by: Vec<WrittenOrderingTerm>,
}

/// The `ordering` member of a clause 5.2.23 Query body (Table 5.2.43-1), whose
/// `orderBy` is a JSON array of terms.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrderingBody {
    /// ICU collation.
    #[serde(default)]
    collation: Option<IcuCollation>,
    /// `GeoJSON` coordinates of the reference geometry, recorded within the
    /// position limit the body is read within.
    #[serde(default, deserialize_with = "request_coordinates::deserialize")]
    coordinates: Option<QueryCoordinates>,
    /// `GeoJSON` geometry type, defaulting to Point when coordinates are present.
    #[serde(default)]
    geometry: Option<GeometryType>,
    /// Ordering terms, one string per term.
    #[serde(rename = "orderBy", default)]
    order_by: Vec<WrittenOrderingTerm>,
}

impl TryFrom<OrderingBody> for OrderingParameters {
    type Error = OrderingError;

    fn try_from(body: OrderingBody) -> Result<OrderingParameters, OrderingError> {
        OrderingParameters::assemble(body.collation, body.coordinates, body.geometry, body.order_by)
    }
}

/// The ordering parameters of a GET query string (clause 6.4.3.2 and Table 6.4.3.2-1): `orderBy` is one
/// comma-separated string, and the reference geometry is `orderFrom` as JSON text with an optional `orderGeometry`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrderingQueryString {
    /// ICU collation.
    #[serde(default)]
    collation: Option<IcuCollation>,
    /// `GeoJSON` coordinates of the reference geometry, as JSON text.
    #[serde(default)]
    order_from: Option<QueryCoordinates>,
    /// `GeoJSON` geometry type, defaulting to Point when `orderFrom` is present.
    #[serde(default, deserialize_with = "deserialize_optional_token")]
    order_geometry: Option<GeometryType>,
    /// Ordering terms, comma-separated.
    #[serde(default, deserialize_with = "deserialize_listed_order_by")]
    order_by: Vec<WrittenOrderingTerm>,
}

// The flattened query parameters read ordering through this impl, so it is the GET binding. The JSON
// `ordering` member reads `OrderingBody` instead: the two bindings spell `orderBy` and the geometry
// differently, and a derive cannot accept both spellings of the same field.
impl<'de> Deserialize<'de> for OrderingParameters {
    fn deserialize<D>(deserializer: D) -> Result<OrderingParameters, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = OrderingQueryString::deserialize(deserializer)?;
        OrderingParameters::assemble(wire.collation, wire.order_from, wire.order_geometry, wire.order_by).map_err(DeserializeError::custom)
    }
}

impl OrderingParameters {
    /// Joins the parts either binding reads into one ordering, validating the reference geometry and checking
    /// that a distance term has one to measure from.
    fn assemble(
        collation: Option<IcuCollation>,
        coordinates: Option<QueryCoordinates>,
        geometry_type: Option<GeometryType>,
        order_by: Vec<WrittenOrderingTerm>,
    ) -> Result<OrderingParameters, OrderingError> {
        let geometry = match (coordinates, geometry_type) {
            (None, None) => None,
            (None, Some(_)) => return Err(OrderingError::GeometryWithoutCoordinates),
            (Some(coordinates), geometry_type) => Some(ordering_reference(coordinates, geometry_type.unwrap_or(GeometryType::Point))?),
        };
        // Table 6.4.3.2-1 makes `orderFrom` mandatory when `orderBy` orders by
        // distance, so a geo-query's geometry never stands in for it.
        if geometry.is_none() && order_by.iter().any(|term| term.direction.is_distance()) {
            return Err(OrderingError::DistanceWithoutReference);
        }
        Ok(OrderingParameters { collation, geometry, order_by })
    }
}

/// The reference geometry `coordinates` of `geometry_type` stand for: read
/// into a geometry, or past the limit the request was read within.
///
/// # Errors
///
/// Returns [`OrderingError::InvalidCoordinates`] for encoded coordinates that
/// are no JSON text, and [`OrderingError::InvalidReferenceGeometry`] for
/// coordinates that do not form a geometry of `geometry_type`.
fn ordering_reference(coordinates: QueryCoordinates, geometry_type: GeometryType) -> Result<OrderingReference, OrderingError> {
    let written = match coordinates {
        QueryCoordinates::PastLimit(limit) => return Ok(OrderingReference::PastLimit(limit)),
        QueryCoordinates::Text(text) => WrittenCoordinates::from_text(&text).map_err(OrderingError::InvalidCoordinates)?,
        QueryCoordinates::Written(written) => written,
    };
    let geometry = written.read_as(geometry_type).map_err(OrderingError::InvalidReferenceGeometry)?;
    Ok(OrderingReference::Read(OrderingGeometry::new(geometry)))
}

/// Reads the GET binding's `orderBy` as the comma-separated terms it spells (Table 6.4.3.2-1).
fn deserialize_listed_order_by<'de, D>(deserializer: D) -> Result<Vec<WrittenOrderingTerm>, D::Error>
where
    D: Deserializer<'de>,
{
    let terms = String::deserialize(deserializer)?;
    listed_values(&terms, ListedMemberKind::OrderingTerm).map_err(DeserializeError::custom)
}

#[cfg(test)]
mod tests {
    use crate::ordering::{
        ordering_direction::OrderingDirection,
        ordering_geometry::OrderingReference,
        ordering_parameters::{OrderingBody, OrderingParameters},
    };
    use andromeda_ngsi_ld_geometry::{geometry_census::GeometryPositionLimit, geometry_type::GeometryType};
    use andromeda_ngsi_ld_representation::{aliased_deserializer::AliasedDeserializer, compact_node::context_reading::ContextReading};
    use serde::Deserialize;
    use std::num::NonZeroUsize;

    /// Reads a Query body `ordering` member: the JSON binding, whose `orderBy` is an array.
    fn from_body(value: &sonic_rs::Value) -> Result<OrderingParameters, String> {
        let body: OrderingBody = sonic_rs::from_value(value).map_err(|error| error.to_string())?;
        OrderingParameters::try_from(body).map_err(|error| error.to_string())
    }

    #[test]
    fn a_point_ordering_deserializes_to_typed_geometry() {
        let ordering = from_body(&sonic_rs::json!({
            "orderBy": ["location;dist-asc"],
            "coordinates": [13.4, 52.5]
        }))
        .expect("valid ordering");
        pretty_assertions::assert_eq!(ordering.order_by[0].direction, OrderingDirection::DistAsc);
        let Some(OrderingReference::Read(reference)) = ordering.geometry else {
            panic!("a read reference geometry: {:?}", ordering.geometry);
        };
        let geometry = reference.geometry.to_geojson();
        pretty_assertions::assert_eq!(geometry.value.type_name(), GeometryType::Point.to_string());
    }

    /// Table 5.2.43-1 and the GET binding: `orderFrom` carries JSON text and `orderBy` a comma-separated list.
    #[test]
    fn the_query_string_spelling_reads_as_the_body_spelling() {
        let ordering: OrderingParameters = sonic_rs::from_value(&sonic_rs::json!({
            "orderBy": "location;dist-asc, name;asc",
            "orderFrom": "[13.4, 52.5]"
        }))
        .expect("valid ordering");
        pretty_assertions::assert_eq!(ordering.order_by.len(), 2);
        let body = from_body(&sonic_rs::json!({
            "orderBy": ["location;dist-asc", "name;asc"],
            "coordinates": [13.4, 52.5]
        }))
        .expect("valid ordering");
        pretty_assertions::assert_eq!(ordering, body);
    }

    /// Table 6.4.3.2-1: `orderFrom` "shall be one if orderBy uses order by
    /// distance", whichever term carries the distance direction.
    #[test]
    fn a_distance_ordering_without_a_reference_geometry_is_rejected() {
        for order_by in ["location;dist-asc", "location;dist-desc", "name;asc,location;dist-asc"] {
            assert!(
                sonic_rs::from_value::<OrderingParameters>(&sonic_rs::json!({ "orderBy": order_by })).is_err(),
                "{order_by}"
            );
            assert!(from_body(&sonic_rs::json!({ "orderBy": [order_by] })).is_err(), "{order_by}");
        }
    }

    /// A quoted IRI holding a comma or a semicolon is one term of the GET binding's list, ordered by that IRI.
    #[test]
    fn a_comma_or_a_semicolon_inside_a_quoted_name_stays_in_its_term() {
        let ordering: OrderingParameters = sonic_rs::from_value(&sonic_rs::json!({ "orderBy": r#""urn:x:(a,b)";desc, "urn:x:a;b""# })).expect("valid ordering");
        let terms: Vec<(&str, OrderingDirection)> = ordering.order_by.iter().map(|term| (term.path.attribute.as_str(), term.direction)).collect();
        pretty_assertions::assert_eq!(terms, [("urn:x:(a,b)", OrderingDirection::Desc), ("urn:x:a;b", OrderingDirection::Asc)]);
    }

    #[test]
    fn a_value_ordering_needs_no_reference_geometry() {
        let ordering: OrderingParameters = sonic_rs::from_value(&sonic_rs::json!({ "orderBy": "name;desc,location" })).expect("valid ordering");
        assert!(ordering.geometry.is_none());
    }

    #[test]
    fn malformed_coordinates_and_geometry_collections_are_rejected() {
        assert!(
            from_body(&sonic_rs::json!({
                "orderBy": ["location;dist-asc"],
                "coordinates": "not coordinates"
            }))
            .is_err()
        );
        assert!(
            from_body(&sonic_rs::json!({
                "orderBy": ["location;dist-asc"],
                "geometry": "GeometryCollection",
                "coordinates": []
            }))
            .is_err()
        );
    }

    /// The JSON body spells the reference geometry `coordinates` and `geometry`; the GET binding spells it
    /// `orderFrom` and `orderGeometry`, so each binding refuses the other's names.
    #[test]
    fn the_query_string_refuses_the_body_spelling_of_the_geometry() {
        for member in [
            sonic_rs::json!({"orderBy": "location;dist-asc", "coordinates": [13.4, 52.5]}),
            sonic_rs::json!({"orderBy": "location;dist-asc", "orderFrom": "[13.4, 52.5]", "geometry": "Point"}),
        ] {
            assert!(sonic_rs::from_value::<OrderingParameters>(&member).is_err(), "{member}");
        }
    }

    #[test]
    fn the_body_refuses_the_query_string_spelling() {
        for member in [
            sonic_rs::json!({"orderBy": ["location;dist-asc"], "orderFrom": "[13.4, 52.5]"}),
            sonic_rs::json!({"orderBy": ["location;dist-asc"], "coordinates": [13.4, 52.5], "orderGeometry": "Point"}),
            sonic_rs::json!({"orderBy": "name;asc"}),
        ] {
            assert!(from_body(&member).is_err(), "{member}");
        }
    }

    #[test]
    fn the_body_orders_by_an_array_of_terms_and_refuses_a_bang_prefix() {
        assert!(from_body(&sonic_rs::json!({"orderBy": ["!name"]})).is_err());
        assert!(from_body(&sonic_rs::json!({"orderBy": ["name;desc"]})).is_ok());
    }

    /// Clause 6.3.2: the `ordering` member of a body read within a position
    /// limit records coordinates past it no further than the limit, and holds
    /// nothing to write; at the limit they read as without one.
    #[test]
    fn an_ordering_reference_past_the_limit_its_body_is_read_within_holds_no_geometry() {
        let body = sonic_rs::json!({"orderBy": ["location;dist-asc"], "geometry": "LineString", "coordinates": [[0, 0], [1, 1], [2, 2]]});
        let within = |positions: usize| {
            let text = body.to_string();
            let mut reader = sonic_rs::Deserializer::from_str(&text);
            let limit = GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit"));
            let read =
                OrderingBody::deserialize(AliasedDeserializer::within(&mut reader, ContextReading::keyword_spellings(), limit)).expect("the ordering reads");
            OrderingParameters::try_from(read).expect("a valid ordering")
        };
        let past = within(2);
        assert!(
            matches!(past.geometry, Some(OrderingReference::PastLimit(limit)) if limit.get() == 2),
            "{past:?}"
        );
        assert!(sonic_rs::to_string(&past).is_err());
        pretty_assertions::assert_eq!(within(3), from_body(&body).expect("valid ordering"));
    }
}
