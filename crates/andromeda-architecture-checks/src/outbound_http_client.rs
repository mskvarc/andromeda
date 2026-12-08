//! Every HTTP request the broker sends goes out on a client that
//! `andromeda-outbound-http` builds.
//!
//! That package starts every client from one base, which names the broker with
//! its `User-Agent`, and holds every network client to the configured address
//! policy. A client built anywhere else would send requests with neither, so no
//! other broker package builds a `reqwest` client or opens a client connection
//! through `hyper`, `hyper-util`, `h2` or `h3` itself. Holding a `reqwest::Client`
//! that package built, and sending on it, is what every other package does.

use crate::source_scan::{collect_use_paths, is_build_script, item_is_test_only, workspace_sources};
use std::{collections::BTreeMap, path::Path};
use syn::{
    File,
    Item,
    ItemUse,
    UseTree,
    visit::{Visit, visit_item, visit_path},
};

/// The package that builds every outbound HTTP client.
const OWNER: &str = "crates/andromeda-outbound-http/";

/// The source roots of the broker: its library packages and the binary's own
/// `src/`. The tooling packages are clients of the broker, not the broker.
const BROKER_ROOTS: [&str; 2] = ["crates/", "src/"];

/// The path prefixes that build an HTTP client or open a client connection.
const CLIENT_CONSTRUCTIONS: &[&[&str]] = &[
    &["reqwest", "ClientBuilder"],
    &["reqwest", "Client", "new"],
    &["reqwest", "Client", "builder"],
    &["reqwest", "Client", "default"],
    &["reqwest", "get"],
    &["reqwest", "blocking"],
    &["hyper", "client"],
    &["hyper_util", "client"],
    &["h2", "client"],
    &["h3", "client"],
];

/// Assert that no broker production source outside `andromeda-outbound-http`
/// builds an HTTP client.
///
/// # Panics
///
/// Panics when a source builds one, or when a source cannot be read or parsed.
pub fn assert_outbound_http_has_one_owner(workspace_root: &str) {
    let violations = workspace_sources(Path::new(workspace_root))
        .iter()
        .filter(|source| is_held(&source.workspace_path))
        .flat_map(|source| source_violations(&source.workspace_path, &source.syntax))
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "an HTTP client is built outside andromeda-outbound-http; build it from that package's builders, so the request names the broker with its User-Agent and keeps to the address policy:\n{}",
        violations.join("\n")
    );
}

/// Whether the source at a workspace-relative path is broker production code
/// the rule holds.
fn is_held(path: &str) -> bool {
    BROKER_ROOTS.iter().any(|root| path.starts_with(root))
        && !path.starts_with(OWNER)
        && !path.contains("/tests/")
        && !path.ends_with("tests.rs")
        && !is_build_script(path)
}

/// The violations in the production source at `workspace_path`.
fn source_violations(workspace_path: &str, syntax: &File) -> Vec<String> {
    let mut imports = Imports::default();
    imports.visit_file(syntax);
    let mut finder = ConstructionFinder {
        path: workspace_path,
        imports: &imports,
        violations: Vec::new(),
    };
    finder.visit_file(syntax);
    finder.violations
}

/// Whether a full path starts with one of [`CLIENT_CONSTRUCTIONS`].
fn constructs_a_client(segments: &[String]) -> bool {
    CLIENT_CONSTRUCTIONS
        .iter()
        .any(|construction| segments.len() >= construction.len() && construction.iter().zip(segments).all(|(expected, segment)| segment == expected))
}

/// What the production imports of one source bind.
#[derive(Debug, Default)]
struct Imports {
    /// The full path each name a `use` binds stands for.
    named: BTreeMap<String, Vec<String>>,
    /// The module each glob import reads every name from.
    globs: Vec<Vec<String>>,
}

impl Imports {
    /// Record every name `tree` binds below `prefix`.
    fn record(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.record(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) => {
                self.named
                    .insert(name.ident.to_string(), [prefix.as_slice(), &[name.ident.to_string()]].concat());
            }
            UseTree::Rename(rename) => {
                self.named
                    .insert(rename.rename.to_string(), [prefix.as_slice(), &[rename.ident.to_string()]].concat());
            }
            UseTree::Glob(_) => self.globs.push(prefix.clone()),
            UseTree::Group(group) => {
                for item in &group.items {
                    self.record(item, prefix);
                }
            }
        }
    }

    /// Every full path `segments`, written in this source, can stand for: the
    /// path itself, the path through the import binding its first segment,
    /// and the path read from each glob-imported module.
    fn readings(&self, segments: &[String]) -> Vec<Vec<String>> {
        let through_import = segments
            .split_first()
            .and_then(|(first, rest)| self.named.get(first).map(|full| [full.as_slice(), rest].concat()));
        let through_globs = self.globs.iter().map(|module| [module.as_slice(), segments].concat());
        [segments.to_vec()].into_iter().chain(through_import).chain(through_globs).collect()
    }
}

impl<'ast> Visit<'ast> for Imports {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.record(&item.tree, &mut Vec::new());
    }
}

/// Finds the client constructions in one production source, outside
/// test-only items.
struct ConstructionFinder<'source> {
    /// Workspace-relative path of the source.
    path: &'source str,
    /// What the source's imports bind.
    imports: &'source Imports,
    /// The constructions found.
    violations: Vec<String>,
}

impl<'ast> Visit<'ast> for ConstructionFinder<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        collect_use_paths(&item.tree, &mut Vec::new(), &mut |segments| {
            if constructs_a_client(segments) {
                self.violations.push(format!("{} imports {}", self.path, segments.join("::")));
            }
        });
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments = path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
        if let Some(reading) = self.imports.readings(&segments).into_iter().find(|reading| constructs_a_client(reading)) {
            self.violations.push(format!("{} builds an HTTP client with {}", self.path, reading.join("::")));
        }
        visit_path(self, path);
    }
}

#[cfg(test)]
mod tests {
    use crate::outbound_http_client::{is_held, source_violations};
    use pretty_assertions::assert_eq;

    fn violations(source: &str) -> Vec<String> {
        source_violations("crates/andromeda-delivery/src/http/transport.rs", &syn::parse_file(source).unwrap())
    }

    #[test]
    fn building_a_reqwest_client_in_any_spelling_is_refused() {
        for source in [
            "use reqwest::ClientBuilder; fn client() { ClientBuilder::new(); }",
            "use reqwest::Client; fn client() { Client::new(); }",
            "use reqwest::Client; fn client() { Client::builder(); }",
            "use reqwest::Client as Http; fn client() { Http::default(); }",
            "use reqwest::*; fn client() { Client::new(); }",
            "fn client() { reqwest::Client::new(); }",
            "async fn fetch() { reqwest::get(\"http://example.org\").await; }",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn opening_a_client_connection_below_reqwest_is_refused() {
        for source in [
            "use hyper::client::conn::http1; fn probe() { http1::handshake(io); }",
            "use hyper_util::client::legacy::Client; fn probe() {}",
            "use h2::client; fn probe() { client::handshake(io); }",
            "use h3::client::SendRequest; fn probe() {}",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn holding_and_sending_on_a_built_client_passes() {
        let source = "use reqwest::{Client, Response}; struct Transport { client: Client } impl Transport { async fn send(&self) -> Response { self.client.get(\"http://example.org\").send().await } }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn a_server_connection_passes() {
        let source = "use hyper_util::server::conn::auto; use h3::server::Connection; fn serve() { auto::Builder::new(executor); }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn a_client_built_in_a_test_passes() {
        let source = "#[cfg(test)] mod tests { use reqwest::Client; fn client() { Client::new(); } }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn the_rule_holds_broker_production_code_outside_the_owner() {
        assert!(is_held("crates/andromeda-federation/src/lib.rs"));
        assert!(is_held("src/main.rs"));
        assert!(!is_held("crates/andromeda-outbound-http/src/client.rs"));
        assert!(!is_held("crates/andromeda-http-server/src/execution/bounds_tests.rs"));
        assert!(!is_held("crates/andromeda-http-entity/tests/jsonld_rejection.rs"));
        assert!(!is_held("crates/andromeda-broker-composition/build.rs"));
        assert!(!is_held("tools/andromeda-test-suite/src/broker.rs"));
    }
}
