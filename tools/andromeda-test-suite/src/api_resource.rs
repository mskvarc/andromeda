//! The resource structure of the NGSI-LD API (clause 6.2): the root every resource path starts with, and the methods
//! Table 6.2-1 defines on each resource, read from the shape of a path, to tell a request that is an operation of the
//! API from any other request a broker sends.

use googletest::{
    description::Description,
    matcher::{Matcher, MatcherBase, MatcherResult},
};
use http::Method;
use wiremock::Request;

/// The apiName and apiVersion every resource path names after the apiRoot and its optional prefix (clause 6.2).
pub const API_ROOT: &str = "/ngsi-ld/v1/";

/// Whether Table 6.2-1 defines `verb` on the resource `path` names, `path` starting with the API root. A trailing `/`
/// is the table's own spelling of a collection, and an empty segment names no resource.
#[must_use]
pub fn is_operation(verb: &Method, path: &str) -> bool {
    let Some(resource) = path.strip_prefix(API_ROOT) else {
        return false;
    };
    let segments: Vec<&str> = resource.strip_suffix('/').unwrap_or(resource).split('/').collect();
    if segments.contains(&"") {
        return false;
    }
    match segments.as_slice() {
        ["entities"] => matches!(*verb, Method::GET | Method::POST | Method::DELETE),
        ["entities", _] => matches!(*verb, Method::GET | Method::DELETE | Method::PATCH | Method::PUT),
        ["entities", _, "attrs"] => matches!(*verb, Method::POST | Method::PATCH),
        ["entities", _, "attrs", _] => matches!(*verb, Method::PATCH | Method::DELETE | Method::PUT),
        ["subscriptions" | "csourceSubscriptions" | "csourceRegistrations" | "jsonldContexts" | "entityMaps"] | ["temporal", "entities" | "entityMaps"] => {
            matches!(*verb, Method::GET | Method::POST)
        }
        [
            "subscriptions" | "csourceSubscriptions" | "csourceRegistrations" | "entityMaps" | "snapshots",
            _,
        ] => {
            matches!(*verb, Method::GET | Method::PATCH | Method::DELETE)
        }
        ["types" | "attributes"] | ["types" | "attributes", _] | ["info", "sourceIdentity"] => *verb == Method::GET,
        ["entityOperations", "create" | "upsert" | "update" | "delete" | "query" | "merge"]
        | ["temporal", "entityOperations", "query"]
        | ["temporal", "entities", _, "attrs"]
        | ["snapshots", _, "clone"] => *verb == Method::POST,
        ["temporal", "entities", _] | ["jsonldContexts", _] => matches!(*verb, Method::GET | Method::DELETE),
        ["temporal", "entities", _, "attrs", _] => *verb == Method::DELETE,
        ["temporal", "entities", _, "attrs", _, _] => matches!(*verb, Method::PATCH | Method::DELETE),
        ["snapshots"] => matches!(*verb, Method::POST | Method::DELETE),
        _ => false,
    }
}

/// A received request that is an operation of the NGSI-LD API: a method Table 6.2-1 defines on a resource below the
/// API root.
#[derive(Debug, Clone, Copy, MatcherBase)]
pub struct ApiOperationMatcher;

/// A received request that is an operation of the NGSI-LD API, its endpoint at the root of its origin.
#[must_use]
pub const fn an_api_operation() -> ApiOperationMatcher {
    ApiOperationMatcher
}

impl Matcher<&Request> for ApiOperationMatcher {
    fn matches(&self, actual: &Request) -> MatcherResult {
        is_operation(&actual.method, actual.url.path()).into()
    }

    fn describe(&self, result: MatcherResult) -> Description {
        match result {
            MatcherResult::Match => "is a method Table 6.2-1 defines on a resource of the NGSI-LD API".into(),
            MatcherResult::NoMatch => "isn't a method Table 6.2-1 defines on a resource of the NGSI-LD API".into(),
        }
    }

    fn explain_match(&self, actual: &Request) -> Description {
        let result = self.describe(self.matches(actual));
        format!("which is {} {}, which {result}", actual.method, actual.url).into()
    }
}

#[cfg(test)]
mod tests {
    use crate::api_resource::{an_api_operation, is_operation};
    use googletest::prelude::*;
    use http::Method;
    use url::Url;
    use wiremock::Request;

    fn received(verb: Method, url: &str) -> Result<Request> {
        Ok(Request {
            url: Url::parse(url)?,
            method: verb,
            headers: http::HeaderMap::new(),
            body: Vec::new(),
        })
    }

    #[test]
    fn a_method_table_6_2_1_defines_on_a_resource_is_an_operation() {
        for (verb, path) in [
            (Method::POST, "/ngsi-ld/v1/entities"),
            (Method::GET, "/ngsi-ld/v1/entities/"),
            (Method::DELETE, "/ngsi-ld/v1/entities"),
            (Method::PUT, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1"),
            (Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1/attrs/"),
            (Method::PUT, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1/attrs/speed"),
            (Method::GET, "/ngsi-ld/v1/csourceRegistrations"),
            (Method::DELETE, "/ngsi-ld/v1/csourceSubscriptions/urn:ngsi-ld:Subscription:1"),
            (Method::GET, "/ngsi-ld/v1/types/Vehicle"),
            (Method::GET, "/ngsi-ld/v1/attributes"),
            (Method::GET, "/ngsi-ld/v1/info/sourceIdentity"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/query"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/merge"),
            (Method::GET, "/ngsi-ld/v1/temporal/entities"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1"),
            (Method::POST, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1/attrs"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1/attrs/speed"),
            (
                Method::PATCH,
                "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1/attrs/speed/urn:ngsi-ld:Instance:1",
            ),
            (Method::POST, "/ngsi-ld/v1/temporal/entityMaps"),
            (Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query"),
            (Method::DELETE, "/ngsi-ld/v1/jsonldContexts/context-1"),
            (Method::PATCH, "/ngsi-ld/v1/entityMaps/urn:ngsi-ld:EntityMap:1"),
            (Method::DELETE, "/ngsi-ld/v1/snapshots"),
            (Method::GET, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1"),
            (Method::POST, "/ngsi-ld/v1/snapshots/urn:ngsi-ld:Snapshot:1/clone"),
        ] {
            assert!(is_operation(&verb, path), "{verb} {path}");
        }
    }

    #[test]
    fn a_method_the_table_leaves_out_or_a_resource_it_lacks_is_no_operation() {
        for (verb, path) in [
            (Method::PUT, "/ngsi-ld/v1/entities"),
            (Method::GET, "/ngsi-ld/v1/entityOperations/query"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/federate"),
            (Method::POST, "/ngsi-ld/v1/federation/query"),
            (Method::PATCH, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1"),
            (Method::GET, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1/attrs/speed/value"),
            (Method::GET, "/ngsi-ld/v1/entities//attrs"),
            (Method::GET, "/ngsi-ld/v1/"),
        ] {
            assert!(!is_operation(&verb, path), "{verb} {path}");
        }
    }

    #[test]
    fn a_path_outside_the_api_root_is_no_operation() {
        for path in ["/entities", "/ngsi-ld/v2/entities", "/prefix/ngsi-ld/v1/entities", "/ngsi-ld/v1"] {
            assert!(!is_operation(&Method::GET, path), "{path}");
        }
    }

    #[gtest]
    fn the_matcher_reads_the_method_and_path_of_a_received_request() -> Result<()> {
        expect_that!(
            &received(Method::GET, "http://source.test/ngsi-ld/v1/entities?type=Vehicle")?,
            an_api_operation()
        );
        verify_that!(
            &received(Method::POST, "http://source.test/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1")?,
            not(an_api_operation())
        )
    }
}
