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

/// Whether Table 6.2-1 defines `verb` on the resource `path` names, `path` starting with the API root.
#[must_use]
pub fn is_operation(verb: &Method, path: &str) -> bool {
    path.strip_prefix(API_ROOT).is_some_and(|resource| defined_methods(resource).contains(verb))
}

/// The methods Table 6.2-1 defines on the resource `resource` names, relative to the API root
/// (`entities/urn:ngsi-ld:Vehicle:1/attrs`); none for a path that names no resource of the table. A query after `?`
/// names no part of the resource, a trailing `/` is the table's own spelling of a collection, and an empty segment
/// names no resource.
#[must_use]
pub fn defined_methods(resource: &str) -> Vec<Method> {
    let path = resource.split_once('?').map_or(resource, |(path, _query)| path);
    let segments: Vec<&str> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
    if segments.contains(&"") {
        return Vec::new();
    }
    let methods: &[Method] = match segments.as_slice() {
        ["entities"] => &[Method::GET, Method::POST, Method::DELETE],
        ["entities", _] => &[Method::GET, Method::DELETE, Method::PATCH, Method::PUT],
        ["entities", _, "attrs"] => &[Method::POST, Method::PATCH],
        ["entities", _, "attrs", _] => &[Method::PATCH, Method::DELETE, Method::PUT],
        ["subscriptions" | "csourceSubscriptions" | "csourceRegistrations" | "jsonldContexts" | "entityMaps"] | ["temporal", "entities" | "entityMaps"] => {
            &[Method::GET, Method::POST]
        }
        [
            "subscriptions" | "csourceSubscriptions" | "csourceRegistrations" | "entityMaps" | "snapshots",
            _,
        ] => &[Method::GET, Method::PATCH, Method::DELETE],
        ["types" | "attributes"] | ["types" | "attributes", _] | ["info", "sourceIdentity"] => &[Method::GET],
        ["entityOperations", "create" | "upsert" | "update" | "delete" | "query" | "merge"]
        | ["temporal", "entityOperations", "query"]
        | ["temporal", "entities", _, "attrs"]
        | ["snapshots", _, "clone"] => &[Method::POST],
        ["temporal", "entities", _] | ["jsonldContexts", _] => &[Method::GET, Method::DELETE],
        ["temporal", "entities", _, "attrs", _] => &[Method::DELETE],
        ["temporal", "entities", _, "attrs", _, _] => &[Method::PATCH, Method::DELETE],
        ["snapshots"] => &[Method::POST, Method::DELETE],
        _ => &[],
    };
    methods.to_vec()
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
    fn matches(&self, actual: &&Request) -> MatcherResult {
        is_operation(&actual.method, actual.url.path()).into()
    }

    fn describe(&self, result: MatcherResult) -> Description {
        match result {
            MatcherResult::Match => "is a method Table 6.2-1 defines on a resource of the NGSI-LD API".into(),
            MatcherResult::NoMatch => "isn't a method Table 6.2-1 defines on a resource of the NGSI-LD API".into(),
        }
    }

    fn explain_match(&self, actual: &&Request) -> Description {
        let result = self.describe(self.matches(actual));
        format!("which is {} {}, which {result}", actual.method, actual.url).into()
    }
}

#[cfg(test)]
mod tests {
    use crate::api_resource::{an_api_operation, defined_methods, is_operation};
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
    fn the_methods_of_a_resource_are_read_from_its_path_without_its_query() {
        expect_that!(
            defined_methods("entities/urn:ngsi-ld:Vehicle:1/attrs/?deleteAll=false"),
            unordered_elements_are![eq(&Method::POST), eq(&Method::PATCH)]
        );
        expect_that!(
            defined_methods("snapshots/urn:ngsi-ld:Snapshot:1"),
            unordered_elements_are![eq(&Method::GET), eq(&Method::PATCH), eq(&Method::DELETE)]
        );
        expect_that!(
            defined_methods("temporal/entities/urn:ngsi-ld:Vehicle:1/attrs/speed/"),
            elements_are![eq(&Method::DELETE)]
        );
    }

    #[gtest]
    fn a_path_naming_no_resource_has_no_methods() {
        for resource in ["entities//attrs", "federation/query", "", "entities/urn:ngsi-ld:Vehicle:1/attrs/speed/value"] {
            expect_that!(defined_methods(resource), is_empty(), "{resource}");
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
