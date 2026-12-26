//! The path of an NGSI-LD endpoint, which its resource paths are appended to.
//!
//! Clause 5.2.9 describes `endpoint` as the URI "through which the Context Source exposes
//! its NGSI-LD interface", which deployments spell both as the origin and as the origin
//! plus `/ngsi-ld/v1`. A path is appended to either without the base being written twice.

use url::Url;

/// The API base every NGSI-LD resource path hangs below (clause 6.2).
const API_BASE: [&str; 2] = ["ngsi-ld", "v1"];

/// The path of the NGSI-LD API at `endpoint`, without a trailing slash.
pub(crate) fn api_path(endpoint: &Url) -> String {
    let prefix = path_prefix(endpoint);
    if ends_with_api_base(endpoint) {
        prefix.to_owned()
    } else {
        format!("{prefix}/{}", API_BASE.join("/"))
    }
}

/// What a path of a namespace other than the API's is appended to below `endpoint`: its path
/// without a trailing slash and without the API base it may end in, empty at the root.
#[must_use]
pub fn path_above_api_base(endpoint: &Url) -> &str {
    let prefix = path_prefix(endpoint);
    if ends_with_api_base(endpoint) {
        prefix.rsplitn(API_BASE.len() + 1, '/').nth(API_BASE.len()).map_or("", rootless)
    } else {
        prefix
    }
}

/// Whether `endpoint` already ends in the API base.
fn ends_with_api_base(endpoint: &Url) -> bool {
    let Some(segments) = endpoint.path_segments() else {
        return false;
    };
    segments.filter(|segment| !segment.is_empty()).collect::<Vec<_>>().ends_with(&API_BASE)
}

/// The path of `endpoint` without its trailing slash, empty at the root.
fn path_prefix(endpoint: &Url) -> &str {
    let path = endpoint.path();
    rootless(path.strip_suffix('/').unwrap_or(path))
}

/// `path`, empty when it is the root alone.
fn rootless(path: &str) -> &str {
    if path == "/" { "" } else { path }
}

#[cfg(test)]
mod tests {
    use crate::endpoint_path::{api_path, path_above_api_base};
    use url::Url;

    #[test]
    fn the_api_base_is_written_once_and_can_be_left_out() {
        for (endpoint, api, above) in [
            ("http://peer", "/ngsi-ld/v1", ""),
            ("http://peer/", "/ngsi-ld/v1", ""),
            ("http://peer//", "/ngsi-ld/v1", ""),
            ("http://peer/a", "/a/ngsi-ld/v1", "/a"),
            ("http://peer/a/", "/a/ngsi-ld/v1", "/a"),
            ("http://peer/a//", "/a//ngsi-ld/v1", "/a/"),
            ("http://peer/ngsi-ld/v1", "/ngsi-ld/v1", ""),
            ("http://peer/ngsi-ld/v1/", "/ngsi-ld/v1", ""),
            ("http://peer//ngsi-ld/v1", "//ngsi-ld/v1", ""),
            ("http://peer/a/ngsi-ld/v1", "/a/ngsi-ld/v1", "/a"),
            ("http://peer/ngsi-ld/v2", "/ngsi-ld/v2/ngsi-ld/v1", "/ngsi-ld/v2"),
        ] {
            let endpoint = Url::parse(endpoint).expect("a URL");
            pretty_assertions::assert_eq!((api_path(&endpoint).as_str(), path_above_api_base(&endpoint)), (api, above), "{endpoint}");
        }
    }
}
