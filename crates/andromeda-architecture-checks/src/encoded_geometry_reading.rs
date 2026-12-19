//! The workspace rule that one reader reads a geometry written as a JSON
//! string.
//!
//! ETSI GS CIM 009 v1.9.1 clause 4.7.2 lets a geometry of an NGSI-LD document
//! be the JSON string encoding it, which the broker holds as the geometry it
//! encodes from the moment the document is admitted. `WrittenGeometry::from_encoded`
//! reads such a string with the visitor an object geometry is read by, so the
//! string and the object it encodes are one geometry, refused alike. Its one
//! caller is `GeoPropertyValue::from_string`, the reading of a string beside
//! the compact reader of a `GeoProperty` value. Every route admitting a
//! geometry string reads it through that: a `GeoProperty` value before JSON-LD
//! expansion, the preparation of a value or an attribute held for the JSON-LD
//! processor and the reading of a String a fragment naming no `type` writes
//! onto a `GeoProperty` the target holds included, and the `location`,
//! `observationSpace` and `operationSpace` of a Context Source Registration
//! (clause 4.7.1). A second caller would be a second reading, which could
//! admit a string the object form refuses or name its members otherwise.
//!
//! The guard reports every use of `from_encoded` in a production source of
//! the broker outside the source of `GeoPropertyValue`: a call, and a path
//! naming the function to pass it on, which a later call would read through.
//! Integration tests, benchmarks, the tooling packages and test-only items are
//! not the broker and are not inspected.

use crate::{
    source_scan::{is_broker_production, workspace_sources},
    test_only::item_is_test_only,
};
use std::path::Path;
use syn::{
    ExprPath,
    Item,
    visit::{Visit, visit_expr_path, visit_item},
};

/// The reader of a geometry written as a JSON string.
const READER: &str = "from_encoded";

/// The one source that may call [`READER`]: the source of
/// `GeoPropertyValue`, whose reading of a string every route reads through.
const READER_OWNER: &str = "crates/andromeda-ngsi-ld-model/src/attribute/geo_property_value.rs";

/// One production site that reads a geometry string outside the source of
/// `GeoPropertyValue`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EncodedGeometrySite {
    /// Workspace-relative path of the file the site lives in.
    pub path: String,
    /// One-based line the reader is named on.
    pub line: usize,
}

impl EncodedGeometrySite {
    /// The single-line report for this site, `path:line: what`.
    #[must_use]
    pub fn report(&self) -> String {
        format!("{}:{}: `{READER}` outside the GeoPropertyValue string reader", self.path, self.line)
    }
}

/// Every production site that reads a geometry string outside the source of
/// `GeoPropertyValue`, sorted by path and line.
///
/// # Panics
///
/// Panics when the workspace source tree cannot be read or parsed.
#[must_use]
pub fn encoded_geometry_sites(workspace_root: &str) -> Vec<EncodedGeometrySite> {
    let mut sites = Vec::new();
    for source in workspace_sources(Path::new(workspace_root)) {
        let path = source.workspace_path.as_str();
        if !is_broker_production(path) || path == READER_OWNER {
            continue;
        }
        let mut visitor = EncodedGeometryVisitor { path, sites: Vec::new() };
        visitor.visit_file(&source.syntax);
        sites.extend(visitor.sites);
    }
    sites.sort();
    sites
}

/// Assert that a geometry written as a JSON string is read by
/// `GeoPropertyValue::from_string` alone.
///
/// # Panics
///
/// Panics on any site [`encoded_geometry_sites`] reports, or when the
/// workspace source tree cannot be read or parsed.
pub fn assert_encoded_geometry_has_one_reader(workspace_root: &str) {
    let sites: Vec<String> = encoded_geometry_sites(workspace_root).iter().map(EncodedGeometrySite::report).collect();
    assert!(
        sites.is_empty(),
        "a geometry written as a JSON string is read by `GeoPropertyValue::from_string` alone, where the document is admitted; read the string through it:\n{}",
        sites.join("\n")
    );
}

/// Collects the uses of the geometry string reader in one parsed source,
/// outside its test-only items.
struct EncodedGeometryVisitor<'path> {
    /// Workspace-relative file currently scanned.
    path: &'path str,
    /// The sites found in the file.
    sites: Vec<EncodedGeometrySite>,
}

impl<'ast> Visit<'ast> for EncodedGeometryVisitor<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_expr_path(&mut self, path: &'ast ExprPath) {
        if let Some(last) = path.path.segments.last()
            && last.ident == READER
        {
            self.sites.push(EncodedGeometrySite {
                path: self.path.to_owned(),
                line: last.ident.span().start().line,
            });
        }
        visit_expr_path(self, path);
    }
}

#[cfg(test)]
mod tests {
    use crate::encoded_geometry_reading::EncodedGeometryVisitor;
    use pretty_assertions::assert_eq;
    use syn::visit::Visit;

    fn lines(source: &str) -> Vec<usize> {
        let syntax = syn::parse_file(source).unwrap_or_else(|error| panic!("fixture parses: {error}"));
        let mut visitor = EncodedGeometryVisitor {
            path: "fixture.rs",
            sites: Vec::new(),
        };
        visitor.visit_file(&syntax);
        visitor.sites.into_iter().map(|site| site.line).collect()
    }

    #[test]
    fn a_geometry_string_read_outside_the_compact_reader_is_reported() {
        assert_eq!(lines("fn read(text: &str) {\n    let _ = WrittenGeometry::from_encoded(text, None);\n}"), [2]);
        assert_eq!(
            lines("fn read(text: &str) { written_geometry::WrittenGeometry::from_encoded(text, positions()); }"),
            [1]
        );
    }

    #[test]
    fn the_reader_passed_on_as_a_function_is_reported() {
        assert_eq!(
            lines("fn read(texts: &[&str]) {\n    let _ = texts.iter().map(|text| (text, None)).map(apply(WrittenGeometry::from_encoded));\n}"),
            [2]
        );
    }

    #[test]
    fn a_value_read_through_the_compact_reader_is_not_reported() {
        assert_eq!(lines("fn read(node: Node) { let _ = GeoPropertyValue::from_node(node); }"), [] as [usize; 0]);
    }

    #[test]
    fn a_test_only_read_is_ignored() {
        assert_eq!(
            lines("#[cfg(test)] mod tests { fn read(text: &str) { let _ = WrittenGeometry::from_encoded(text, None); } }"),
            [] as [usize; 0]
        );
    }
}
