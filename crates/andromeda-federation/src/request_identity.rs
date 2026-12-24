//! What a Context Source sees of a request, by which two requests are told
//! apart.

use http::{HeaderName, HeaderValue, Method};
use reqwest::{Body, Request};
use url::Url;

/// A built request as its Context Source receives it.
///
/// Two requests of one identity name the same endpoint, tenant, `@context`,
/// Entity Map and parameters, and carry the same headers and body, so the
/// source can't tell them apart. How long an answer is waited for is no part of
/// it. It isn't `Debug`: a header may hold a credential.
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct RequestIdentity {
    /// The HTTP method.
    method: Method,
    /// Where the request goes, query included.
    url: Url,
    /// The headers, sorted by name, the values of one name in their order.
    headers: Vec<(HeaderName, HeaderValue)>,
    /// The body, which every forwarded request holds in memory; `None` for a
    /// request without one.
    body: Option<Vec<u8>>,
}

impl RequestIdentity {
    /// The identity of `request`.
    pub(crate) fn of(request: &Request) -> RequestIdentity {
        // clone: the identity outlives the request, which is consumed when it is sent
        let mut headers: Vec<(HeaderName, HeaderValue)> = request.headers().iter().map(|(name, value)| (name.clone(), value.clone())).collect();
        headers.sort_by(|(one, _), (other, _)| one.as_str().cmp(other.as_str()));
        RequestIdentity {
            method: request.method().clone(),
            url: request.url().clone(),
            headers,
            body: request.body().and_then(Body::as_bytes).map(<[u8]>::to_vec),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::request_identity::RequestIdentity;
    use reqwest::{Client, RequestBuilder};

    const URL: &str = "http://source/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1?timerel=after";

    fn identity(request: RequestBuilder) -> RequestIdentity {
        RequestIdentity::of(&request.build().expect("the request builds"))
    }

    #[test]
    fn requests_that_differ_in_nothing_the_source_sees_are_one() {
        let client = Client::new();
        let one = identity(client.get(URL).header("accept", "application/json").header("ngsild-tenant", "fleet"));
        let other = identity(client.get(URL).header("ngsild-tenant", "fleet").header("accept", "application/json"));
        assert!(one == other);
    }

    #[test]
    fn a_method_a_parameter_a_header_or_a_body_tells_two_requests_apart() {
        let client = Client::new();
        let read = || client.get(URL).header("ngsild-tenant", "fleet");
        let batch = |body: &'static str| identity(client.post(URL).body(body));
        assert!(identity(read()) != identity(client.get(URL)));
        assert!(identity(read()) != identity(client.get(URL).header("ngsild-tenant", "depot")));
        assert!(identity(read()) != identity(read().header("x-key", "1")));
        assert!(identity(read()) != identity(client.get(format!("{URL}&attrs=speed")).header("ngsild-tenant", "fleet")));
        assert!(identity(client.get(URL)) != identity(client.post(URL)));
        assert!(batch(r#"{"type":"Query"}"#) != batch(r#"{"type":"Query","q":"speed"}"#));
        assert!(batch("{}") == batch("{}"));
    }
}
