//! The header fields a relay hands on: those of the message, without the fields that describe one connection (IETF
//! RFC 9110 section 7.6.1) and without the `Host` and `Content-Length` each hop derives from its own target and body.

use http::{
    HeaderMap,
    HeaderName,
    header::{CONNECTION, CONTENT_LENGTH, HOST, TE, TRANSFER_ENCODING, UPGRADE},
};

/// `headers` without the fields that describe one connection rather than the message (IETF RFC 9110 section 7.6.1),
/// those its `Connection` field names included, and without the `Host` and `Content-Length` the next hop derives from
/// its own target and body.
#[must_use]
pub fn end_to_end(mut headers: HeaderMap) -> HeaderMap {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    let per_hop = [
        CONNECTION,
        CONTENT_LENGTH,
        HOST,
        TE,
        TRANSFER_ENCODING,
        UPGRADE,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ];
    for name in per_hop.into_iter().chain(named) {
        headers.remove(name);
    }
    headers
}

#[cfg(test)]
mod tests {
    use crate::end_to_end_fields::end_to_end;
    use googletest::prelude::*;
    use http::{HeaderMap, HeaderValue};
    use std::result::Result as StdResult;

    #[gtest]
    fn the_fields_of_one_hop_and_those_connection_names_are_left_out() -> Result<()> {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("connection", "keep-alive, x-hop"),
            ("keep-alive", "timeout=5"),
            ("x-hop", "1"),
            ("host", "relay:4000"),
            ("content-length", "12"),
            ("transfer-encoding", "chunked"),
            ("te", "trailers"),
            ("upgrade", "h2c"),
            ("proxy-connection", "close"),
            ("accept", "application/json"),
            ("link", "<https://example.org/context.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\""),
            ("ngsild-tenant", "tenant-1"),
            ("via", "1.1 broker-a"),
        ] {
            headers.append(name, HeaderValue::from_static(value));
        }
        let kept = end_to_end(headers);
        let names: Vec<&str> = kept.keys().map(http::HeaderName::as_str).collect();
        verify_that!(names, unordered_elements_are![eq(&"accept"), eq(&"link"), eq(&"ngsild-tenant"), eq(&"via")])
    }

    #[gtest]
    fn every_value_of_an_end_to_end_field_is_kept() -> Result<()> {
        let mut headers = HeaderMap::new();
        headers.append("accept", HeaderValue::from_static("application/json"));
        headers.append("accept", HeaderValue::from_static("application/ld+json"));
        let kept = end_to_end(headers);
        let values = kept.get_all("accept").iter().map(HeaderValue::to_str).collect::<StdResult<Vec<_>, _>>()?;
        verify_that!(values, elements_are![eq(&"application/json"), eq(&"application/ld+json")])
    }
}
