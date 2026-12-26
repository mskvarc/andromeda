//! The one decoding of a request's query string into its operation's parameter
//! set (clause 6.3.20).
//!
//! Every parameter name is read into the typed [`QueryParameter`] vocabulary
//! and checked against the operation's [`QueryParameterSet`] before any value
//! is decoded, so a parameter the operation does not define is refused by name.
//! Every value is then held to the text the broker can hold, so a value no
//! store statement could carry is refused by name as well, on every operation.
//!
//! A value that fails is named on the failure path alone. The failure of a
//! value read straight into its member carries the name. A parameter read inside a
//! flattened group (the page, the geoquery, the ordering) is decoded from a
//! buffer that hides its name, so the parameter whose value alone fails the
//! same way the whole query did is named instead. A failure no single
//! parameter reproduces is a combination of parameters and names none.

use crate::query_refusal::QueryRefusal;
use andromeda_ngsi_ld_number::held_text::admit_held_text;
use andromeda_ngsi_ld_request::{
    decoded_pairs::decoded_pairs,
    query_parameter::{QueryParameter, QueryParameterSet},
};
use pct::form::{self, DeserializeError, Deserializer};
use serde::de::DeserializeOwned;

/// Decode `query` into the parameter set `T`.
///
/// # Errors
///
/// Returns [`QueryRefusal::Undefined`] for a name outside the vocabulary,
/// [`QueryRefusal::NotDefinedHere`] for one `T` does not define,
/// [`QueryRefusal::Unholdable`] for a value the broker cannot hold,
/// [`QueryRefusal::Value`] for a value that does not decode, and
/// [`QueryRefusal::Combination`] for parameters that only fail together.
pub fn decode_query<T>(query: &str) -> Result<T, QueryRefusal>
where
    T: DeserializeOwned + QueryParameterSet,
{
    for (name, value) in decoded_pairs(query) {
        let parameter: QueryParameter = name.parse().map_err(|_undefined| QueryRefusal::Undefined)?;
        if !T::defines(parameter) {
            return Err(QueryRefusal::NotDefinedHere(parameter));
        }
        admit_held_text(&value).map_err(|source| QueryRefusal::Unholdable { parameter, source })?;
    }
    form::from_str(query).map_err(|source| match named_parameter(&source).or_else(|| isolated_parameter::<T>(query, &source)) {
        Some(parameter) => QueryRefusal::Value { parameter, source },
        None => QueryRefusal::Combination(source),
    })
}

/// The parameter `failure` is about, when it knows one.
fn named_parameter(failure: &DeserializeError) -> Option<QueryParameter> {
    failure.name()?.parse().ok()
}

/// The first parameter of `query` whose pairs alone fail to decode with
/// `failure`.
fn isolated_parameter<T: DeserializeOwned>(query: &str, failure: &DeserializeError) -> Option<QueryParameter> {
    decoded_pairs(query).find_map(|(name, _value)| {
        let alone = form::parse(query).filter(|(other, _value)| other.decode_utf8_lossy() == name);
        T::deserialize(Deserializer::new(alone))
            .err()
            .filter(|error| error == failure)
            .and_then(|_alike| name.parse().ok())
    })
}

#[cfg(test)]
mod tests {
    use crate::{query_decoding::decode_query, query_refusal::QueryRefusal};
    use andromeda_ngsi_ld_request::{
        empty::EmptyParams,
        entity::GetEntityParams,
        local::LocalOnlyParams,
        query::entity::parameters::EntityQueryParameters,
        query_parameter::QueryParameter,
    };
    use std::fmt::Debug;

    /// The parameter a refusal names, if any.
    fn named<T: Debug>(result: Result<T, QueryRefusal>) -> Option<QueryParameter> {
        match result.expect_err("the query is refused") {
            QueryRefusal::NotDefinedHere(parameter) | QueryRefusal::Value { parameter, .. } | QueryRefusal::Unholdable { parameter, .. } => Some(parameter),
            QueryRefusal::Undefined | QueryRefusal::Combination(_) => None,
        }
    }

    #[test]
    fn a_defined_query_decodes() {
        let params = decode_query::<LocalOnlyParams>("local=true").expect("decodes");
        pretty_assertions::assert_eq!(params.local, Some(true));
    }

    #[test]
    fn a_name_outside_the_vocabulary_is_undefined() {
        assert!(matches!(decode_query::<EntityQueryParameters>("limitt=3"), Err(QueryRefusal::Undefined)));
    }

    #[test]
    fn a_parameter_another_operation_defines_is_named() {
        pretty_assertions::assert_eq!(named(decode_query::<EmptyParams>("limit=3")), Some(QueryParameter::Limit));
        pretty_assertions::assert_eq!(named(decode_query::<LocalOnlyParams>("local=true&count=true")), Some(QueryParameter::Count));
    }

    #[test]
    fn a_value_outside_a_flattened_group_is_named() {
        pretty_assertions::assert_eq!(named(decode_query::<EntityQueryParameters>("count=yes")), Some(QueryParameter::Count));
        pretty_assertions::assert_eq!(named(decode_query::<EntityQueryParameters>("type=Building&q=(")), Some(QueryParameter::Q));
        pretty_assertions::assert_eq!(named(decode_query::<GetEntityParams>("join=sideways")), Some(QueryParameter::Join));
    }

    #[test]
    fn a_value_inside_a_flattened_group_is_named() {
        pretty_assertions::assert_eq!(
            named(decode_query::<EntityQueryParameters>("type=Building&limit=abc")),
            Some(QueryParameter::Limit)
        );
        pretty_assertions::assert_eq!(
            named(decode_query::<EntityQueryParameters>("type=Building&orderBy=name&orderGeometry=Sphere")),
            Some(QueryParameter::OrderGeometry)
        );
    }

    #[test]
    fn a_georel_without_its_geometry_is_named() {
        pretty_assertions::assert_eq!(
            named(decode_query::<EntityQueryParameters>("type=Building&georel=near%3BmaxDistance%3D%3D10")),
            Some(QueryParameter::Georel)
        );
    }

    /// A parameter is written once, inside a flattened group and outside one, and a second
    /// value is no list.
    #[test]
    fn a_repeated_parameter_is_refused_by_name() {
        for (query, detail) in [
            ("type=Vehicle&type=Building", "invalid query parameter type: duplicate field `type`"),
            ("id=urn:x:1&type=Vehicle&id=urn:x:2", "invalid query parameter id: duplicate field `id`"),
            ("type=Vehicle&limit=3&limit=3", "invalid query parameter limit: duplicate field `limit`"),
            ("type=Vehicle&li%6Dit=3&limit=3", "invalid query parameter limit: duplicate field `limit`"),
        ] {
            pretty_assertions::assert_eq!(decode_query::<EntityQueryParameters>(query).expect_err(query).to_string(), detail, "{query}");
        }
    }

    /// A Boolean or a number that does not decode is refused naming the rule
    /// it breaks; a value that is none of a parameter's tokens is named with
    /// the tokens, so the client sees what to write instead.
    #[test]
    fn a_refused_value_is_named_only_where_it_is_none_of_the_tokens() {
        for (query, detail) in [
            ("count=sideways", "invalid query parameter count: not true or false"),
            ("limit=sideways", "invalid query parameter limit: not a non-negative integer"),
            ("join=sideways", "invalid query parameter join: 'sideways' is not one of inline, flat, @none"),
            (
                "orderBy=name&orderGeometry=sideways",
                "invalid query parameter orderGeometry: 'sideways' is not one of Point, MultiPoint, LineString, MultiLineString, Polygon, MultiPolygon",
            ),
        ] {
            pretty_assertions::assert_eq!(decode_query::<EntityQueryParameters>(query).expect_err(query).to_string(), detail, "{query}");
        }
    }

    /// A value holding U+0000, spelled `%00`, is refused by the parameter that
    /// carries it, whichever parameter and operation it is.
    #[test]
    fn a_value_holding_u0000_is_refused_naming_its_parameter() {
        for (query, parameter) in [
            ("type=Building&q=name%3D%3D%22a%00b%22", QueryParameter::Q),
            ("idPattern=urn%3Ax%00", QueryParameter::IdPattern),
            ("type=Building&lang=%00", QueryParameter::Lang),
        ] {
            let refused = decode_query::<EntityQueryParameters>(query);
            assert!(
                matches!(refused, Err(QueryRefusal::Unholdable { parameter: named, .. }) if named == parameter),
                "{query}: {refused:?}"
            );
        }
        assert!(matches!(decode_query::<LocalOnlyParams>("local=%00"), Err(QueryRefusal::Unholdable { .. })));
    }

    /// The escape spelled out in a value is six characters, not U+0000.
    #[test]
    fn a_value_spelling_the_escape_without_the_character_decodes() {
        assert!(decode_query::<EntityQueryParameters>("type=Building&q=name%3D%3D%22%5Cu0001%22").is_ok());
    }
}
