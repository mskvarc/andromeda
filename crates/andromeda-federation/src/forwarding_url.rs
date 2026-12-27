//! Standards-safe construction of federated context-source URLs.

use crate::{endpoint_path::api_path, error::FederationError, federation_invariant::FederationInvariant};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_request::decoded_pairs::decoded_pairs;
use pct::{Encoder, form, whatwg};
use std::borrow::Cow;
use strum::{Display, EnumString};
use url::Url;

/// Writes a text other than `.` and `..` as one segment of the path of an HTTP URL: what the
/// WHATWG path set escapes, and the `/`, the `\` and the `%` that would split the segment or
/// change it.
const SEGMENT: Encoder = whatwg::PATH.set().remove(b'/').remove(b'\\').encoder();

/// A segment a URL reads as a step within its path, and never as a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString)]
pub enum PathStep {
    /// The path itself.
    #[strum(serialize = ".")]
    Current,
    /// The path above it.
    #[strum(serialize = "..")]
    Parent,
}

/// Append API-relative path segments and the pairs of a query string to a registration
/// endpoint.
///
/// `path` is the resource path below the API base, so the caller never spells
/// `ngsi-ld/v1` and an endpoint already carrying it is joined without doubling.
/// `query_string` is absent for a request that carries no query; a present one
/// holding no pair adds none either, so no URL ends in a bare `?`.
///
/// # Errors
///
/// Returns [`FederationInvariant::EndpointCannotBeBase`] for an endpoint without a path to
/// append to, and [`FederationInvariant::PathStep`] for a segment that is `.` or `..`. A URL
/// reads those as steps, escaped or not, so the request would reach another resource than the
/// one named.
pub(crate) fn forwarding_url(endpoint: &Url, path: &[&str], query_string: Option<&str>) -> Result<Url, FederationError> {
    if endpoint.cannot_be_a_base() {
        let endpoint = Box::new(endpoint.clone()); // clone: the error owns the endpoint it names
        return Err(FederationInvariant::EndpointCannotBeBase { endpoint }.into());
    }
    let mut below = api_path(endpoint);
    for segment in path {
        if let Ok(step) = segment.parse::<PathStep>() {
            return Err(FederationInvariant::PathStep(step).into());
        }
        below.push('/');
        SEGMENT.encode_into(segment, &mut below);
    }
    let mut url = endpoint.clone(); // clone: a forwarding target owns a mutated URL while the registration remains reusable
    url.set_path(&below);
    if let Some(query_string) = query_string {
        append_pairs(&mut url, decoded_pairs(query_string));
    }
    Ok(url)
}

/// The name of the clause 6.3.18 local-scope parameter.
const LOCAL_PARAMETER: &str = "local";

/// The name of the clause 6.3.10 page-start parameter.
const OFFSET_PARAMETER: &str = "offset";

/// The decoded query parameters of `url`, in the order written.
pub(crate) fn parameters_of(url: &Url) -> impl Iterator<Item = (Cow<'_, str>, Cow<'_, str>)> {
    decoded_pairs(url.query().unwrap_or_default())
}

/// The decoded value of the first query parameter of `url` named `parameter`.
pub(crate) fn parameter_of<'u>(url: &'u Url, parameter: &str) -> Option<Cow<'u, str>> {
    parameters_of(url).find(|(name, _)| name == parameter).map(|(_, value)| value)
}

/// `url` with `pairs` for its query.
pub(crate) fn with_parameters<N: AsRef<str>, V: AsRef<str>>(url: &Url, pairs: impl IntoIterator<Item = (N, V)>) -> Url {
    let mut query = String::new();
    form::Serializer::new(&mut query).extend_pairs(pairs);
    let mut asked = url.clone(); // clone: the request is sent beside the one it is made from
    asked.set_query(Some(&query));
    asked
}

/// Append `pairs` to the query of `url`, whose own text stays as written. A URL without a
/// query keeps none when there is no pair.
fn append_pairs<N: AsRef<str>, V: AsRef<str>>(url: &mut Url, pairs: impl IntoIterator<Item = (N, V)>) {
    let mut query = url.query().unwrap_or_default().to_owned();
    form::Serializer::new(&mut query).extend_pairs(pairs);
    if !query.is_empty() {
        url.set_query(Some(&query));
    }
}

/// The forwarded URL limited to the local scope by `local=true` (clause 6.3.18), which
/// is how clause 5.5.13's local scope binds in HTTP when a registration sets `localOnly`.
///
/// The registration decides the scope whatever the client asked of this broker, so any
/// other `local` gives way. A URL already naming the local scope is left as it is: the
/// next-page pointer a source hands back (clause 6.3.10) repeats the parameters of the
/// request that produced it, and a second `local` would be a malformed repetition of a
/// single-valued parameter.
pub(crate) fn with_local_scope(mut url: Url) -> Url {
    if parameters_of(&url)
        .filter(|(name, _)| name == LOCAL_PARAMETER)
        .map(|(_, value)| value)
        .eq(["true"])
    {
        return url;
    }
    if parameter_of(&url, LOCAL_PARAMETER).is_some() {
        url = with_parameters(&url, parameters_of(&url).filter(|(name, _)| name != LOCAL_PARAMETER));
    }
    append_pairs(&mut url, [(LOCAL_PARAMETER, "true")]);
    url
}

/// The same forwarded URL asking for the page that starts at `offset` (clause
/// 6.3.10), replacing an `offset` it already carried.
pub(crate) fn with_offset(url: &Url, offset: u64) -> Url {
    let kept = parameters_of(url).filter(|(name, _)| name != OFFSET_PARAMETER);
    with_parameters(url, kept.chain([(OFFSET_PARAMETER.into(), offset.to_string().into())]))
}

/// The `offset` a forwarded URL asks for, `None` where it names none.
pub(crate) fn offset_of(url: &Url) -> Option<u64> {
    parameter_of(url, OFFSET_PARAMETER)?.parse().ok()
}

/// Build a forwarding URL for entity queries.
pub(crate) fn build_query_url(endpoint: &Url, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["entities"], Some(query_string))
}

/// Build a forwarding URL for entity retrieval by ID.
pub(crate) fn build_retrieve_url(endpoint: &Url, entity_id: &Identifier, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["entities", entity_id.as_str()], Some(query_string))
}

/// Build a forwarding URL for a batch entity query (clause 6.23: POST
/// `/entityOperations/query`), carrying the page parameters of `query_string`.
pub(crate) fn build_batch_query_url(endpoint: &Url, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["entityOperations", "query"], Some(query_string))
}

/// Build a forwarding URL for discovery queries (types, attributes), whose
/// path is `segments`: the collection and, when one is addressed, the type
/// or attribute name, which stays one segment even when it is
/// a full IRI.
pub(crate) fn build_discovery_url(endpoint: &Url, segments: &[&str], query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, segments, Some(query_string))
}

/// Build a forwarding URL for temporal entity queries.
pub(crate) fn build_temporal_query_url(endpoint: &Url, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["temporal", "entities"], Some(query_string))
}

/// Build a forwarding URL for temporal entity retrieval by ID.
pub(crate) fn build_temporal_retrieve_url(endpoint: &Url, entity_id: &Identifier, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["temporal", "entities", entity_id.as_str()], Some(query_string))
}

/// Build a forwarding URL creating an `EntityMap` for Query Entities (clause
/// 6.34.3.1).
pub(crate) fn build_entity_map_url(endpoint: &Url, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["entityMaps"], Some(query_string))
}

/// Build a forwarding URL creating an `EntityMap` for Query Temporal Evolution
/// of Entities (clause 6.35.3.1).
pub(crate) fn build_temporal_entity_map_url(endpoint: &Url, query_string: &str) -> Result<Url, FederationError> {
    forwarding_url(endpoint, &["temporal", "entityMaps"], Some(query_string))
}

#[cfg(test)]
mod tests {
    use crate::{
        error::FederationError,
        federation_invariant::FederationInvariant,
        forwarding_url::{PathStep, build_retrieve_url, forwarding_url, with_local_scope, with_offset, with_parameters},
    };
    use url::Url;

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("valid URL")
    }

    #[test]
    fn an_endpoint_without_the_api_base_gets_it_appended() {
        for endpoint in ["http://peer", "http://peer/"] {
            pretty_assertions::assert_eq!(
                forwarding_url(&url(endpoint), &["entities"], None).expect("joins").as_str(),
                "http://peer/ngsi-ld/v1/entities",
                "{endpoint}"
            );
        }
    }

    #[test]
    fn an_endpoint_already_ending_in_the_api_base_is_not_doubled() {
        for endpoint in ["http://peer/ngsi-ld/v1", "http://peer/ngsi-ld/v1/"] {
            pretty_assertions::assert_eq!(
                forwarding_url(&url(endpoint), &["entities"], None).expect("joins").as_str(),
                "http://peer/ngsi-ld/v1/entities",
                "{endpoint}"
            );
        }
        pretty_assertions::assert_eq!(
            forwarding_url(&url("http://peer/prefix/ngsi-ld/v1"), &["entities"], None)
                .expect("joins")
                .as_str(),
            "http://peer/prefix/ngsi-ld/v1/entities"
        );
    }

    #[test]
    fn a_prefixed_endpoint_keeps_its_prefix_below_the_base() {
        pretty_assertions::assert_eq!(
            forwarding_url(&url("http://peer/prefix"), &["entities"], None).expect("joins").as_str(),
            "http://peer/prefix/ngsi-ld/v1/entities"
        );
    }

    /// A `/` and a `%` are URI characters an identifier may carry, but in a
    /// path segment they would split it or be decoded at the peer, so both are
    /// escaped to keep the identifier one segment spelled as the client sent it.
    #[test]
    fn an_entity_identifier_is_one_segment_and_the_query_pairs_are_encoded() {
        let id = "urn:ngsi-ld:Vehicle:A/1%20".parse().expect("valid URI");
        let built = build_retrieve_url(&url("http://peer"), &id, "attrs=speed&type=Vehicle").expect("joins");
        pretty_assertions::assert_eq!(
            built.as_str(),
            "http://peer/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:A%2F1%2520?attrs=speed&type=Vehicle"
        );
    }

    /// An Attribute named by an IRI is one segment of the path, whatever delimiters the IRI
    /// holds, and a source tells one spelling from another.
    #[test]
    fn an_attribute_iri_is_one_segment_and_one_query_value() {
        let attribute = "https://example.org/a?b=c#d";
        let built = forwarding_url(
            &url("http://peer/prefix"),
            &["entities", "urn:ngsi-ld:Vehicle:\u{e9}[1]|~", "attrs", attribute],
            Some("attrs=https%3A%2F%2Fexample.org%2Fa%3Fb%3Dc%23d&q=name==\"a+b~\"&local"),
        );
        pretty_assertions::assert_eq!(
            built.expect("joins").as_str(),
            concat!(
                "http://peer/prefix/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:%C3%A9[1]|~/attrs/https:%2F%2Fexample.org%2Fa%3Fb=c%23d",
                "?attrs=https%3A%2F%2Fexample.org%2Fa%3Fb%3Dc%23d&q=name%3D%3D%22a+b%7E%22&local="
            )
        );
    }

    #[test]
    fn a_step_in_place_of_a_name_is_refused() {
        for (segment, step) in [(".", PathStep::Current), ("..", PathStep::Parent)] {
            let refused = forwarding_url(&url("http://peer"), &["entities", "urn:ngsi-ld:Vehicle:1", segment], None);
            assert!(
                matches!(&refused, Err(FederationError::Internal(invariant)) if matches!(&**invariant, FederationInvariant::PathStep(named) if *named == step)),
                "{refused:?}"
            );
        }
        // An HTTP URL reads a `\` as a `/`.
        let kept = forwarding_url(&url("http://peer"), &["entities", "urn:x:/../..", "x:\\..\\..", "%2e%2e", "..."], None).expect("joins");
        pretty_assertions::assert_eq!(kept.as_str(), "http://peer/ngsi-ld/v1/entities/urn:x:%2F..%2F../x:%5C..%5C../%252e%252e/...");
    }

    #[test]
    fn the_query_of_an_endpoint_stays_before_the_forwarded_one() {
        let built = forwarding_url(&url("http://peer/?key=a%20b'c"), &["types"], Some("details=true"));
        pretty_assertions::assert_eq!(built.expect("joins").as_str(), "http://peer/ngsi-ld/v1/types?key=a%20b%27c&details=true");
    }

    /// The WHATWG form encoding: a space is a `+`, and only letters, digits and `*-._` stay.
    #[test]
    fn a_value_is_written_in_form_encoding() {
        for (value, written) in [
            ("a b", "a+b"),
            ("a+b", "a%2Bb"),
            ("\u{e9}", "%C3%A9"),
            ("~", "%7E"),
            ("*-._", "*-._"),
            ("50%", "50%25"),
            ("", ""),
        ] {
            let asked = with_parameters(&url("http://peer/ngsi-ld/v1/entities?type=Vehicle"), [("q", value)]);
            pretty_assertions::assert_eq!(asked.as_str(), format!("http://peer/ngsi-ld/v1/entities?q={written}"), "{value:?}");
        }
    }

    #[test]
    fn the_local_scope_parameter_is_appended_after_the_forwarded_query() {
        let built = forwarding_url(&url("http://peer"), &["entities"], Some("type=Vehicle")).expect("joins");
        pretty_assertions::assert_eq!(with_local_scope(built).as_str(), "http://peer/ngsi-ld/v1/entities?type=Vehicle&local=true");
    }

    /// A next-page pointer repeats the local scope of the request that produced
    /// it, and is asked for as the source wrote it.
    #[test]
    fn a_url_already_naming_the_local_scope_is_left_as_written() {
        let paged = "http://peer/ngsi-ld/v1/entities?type=Vehicle&local=true&cursor=a%20b%2Bc&offset=1000";
        pretty_assertions::assert_eq!(with_local_scope(url(paged)).as_str(), paged);
    }

    /// Clause 5.5.13: the registration specifies the local scope, and a client's
    /// `local=false` limits nothing at the source.
    #[test]
    fn the_local_scope_replaces_any_other_the_url_names() {
        for (named, scoped) in [
            ("local=false", "local=true"),
            (
                "options=keyValues&local=false&type=Vehicle%7CCar",
                "options=keyValues&type=Vehicle%7CCar&local=true",
            ),
            ("local=true&type=Vehicle&local=false", "type=Vehicle&local=true"),
        ] {
            let asked = with_local_scope(url(&format!("http://peer/ngsi-ld/v1/types?{named}")));
            pretty_assertions::assert_eq!(asked.query(), Some(scoped), "{named}");
        }
    }

    /// Clause 6.3.10: a page is requested by its start, replacing the start the
    /// previous page was requested with and keeping every other parameter.
    #[test]
    fn a_page_start_replaces_the_previous_one() {
        let first = url("http://peer/ngsi-ld/v1/entityOperations/query?limit=1000");
        let second = with_offset(&first, 1000);
        pretty_assertions::assert_eq!(second.as_str(), "http://peer/ngsi-ld/v1/entityOperations/query?limit=1000&offset=1000");
        pretty_assertions::assert_eq!(
            with_offset(&second, 2000).as_str(),
            "http://peer/ngsi-ld/v1/entityOperations/query?limit=1000&offset=2000"
        );
    }

    #[test]
    fn the_batch_query_url_is_the_entity_operations_query_resource() {
        use crate::forwarding_url::build_batch_query_url;
        for endpoint in ["http://peer", "http://peer/ngsi-ld/v1"] {
            pretty_assertions::assert_eq!(
                build_batch_query_url(&url(endpoint), "limit=1000").expect("joins").as_str(),
                "http://peer/ngsi-ld/v1/entityOperations/query?limit=1000",
                "{endpoint}"
            );
        }
    }
}
