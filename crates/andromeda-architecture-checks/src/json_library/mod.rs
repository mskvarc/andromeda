//! The workspace-wide rule that JSON is read and written by sonic-rs alone.
//!
//! Every JSON decode and encode in Andromeda runs on sonic-rs. The gate fails,
//! with `path:line`, on every manifest or source that would bring the other
//! library in: a dependency on it (any dependency table, target-specific and
//! patch tables included, and a `package` rename of it), a feature of
//! reqwest, sqlx, bigdecimal or a jsonld crate that bridges to it, a sonic-rs
//! feature a table may not enable, a Rust source that names it, an axum or
//! sqlx JSON wrapper (each runs it inside), sonic-rs's `RawNumber` in
//! production code (it reads a quoted number as a number), sonic-rs's
//! decodes from bytes or from a reader in production code (`from_slice`,
//! `from_reader`, `Deserializer::from_slice`, `Deserializer::from_reader`; the
//! parser does not check the UTF-8 of a string it skips), and the private
//! member names sonic-rs passes its raw-value protocol under, outside the one
//! module that speaks that protocol. Sources are read as text for names and as syntax for
//! wrapper paths, tests and build scripts included.
//!
//! The RFC 8785 canonical JSON writer, whose crate name begins like the
//! forbidden library's, is named exactly and allowed. The gate's own directory
//! is the only place the forbidden library is named and is never scanned.

pub(crate) mod forbidden;
mod manifest;
mod source;
#[cfg(test)]
mod tests;

use crate::{
    dependencies::workspace_manifest_paths,
    json_library::{forbidden::OWN_SOURCES, manifest::manifest_violations, source::source_violations},
    source_scan::every_workspace_source,
    workspace_file::read_workspace_file,
};
use std::path::Path;

/// Every violation of the JSON library rule in the workspace at
/// `workspace_root`, as `path:line: message`, sorted.
///
/// # Panics
///
/// Panics when a source or manifest directory cannot be listed or a source
/// does not parse.
#[must_use]
pub fn json_library_violations(workspace_root: &str) -> Vec<String> {
    let root = Path::new(workspace_root);
    let mut violations = Vec::new();
    for manifest in workspace_manifest_paths(root) {
        let relative = manifest.strip_prefix(root).unwrap_or(&manifest).to_string_lossy().replace('\\', "/");
        if let Some(text) = read_workspace_file(root, &relative, &mut violations) {
            violations.extend(manifest_violations(&relative, &text));
        }
    }
    for source in every_workspace_source(root) {
        if !source.workspace_path.starts_with(OWN_SOURCES) {
            violations.extend(source_violations(&source.workspace_path, &source.text, &source.syntax));
        }
    }
    violations.sort();
    violations.dedup();
    violations
}

/// Assert that every workspace manifest and source keeps JSON on sonic-rs.
///
/// # Panics
///
/// Panics on any violation, or when a manifest or source cannot be read.
pub fn assert_json_runs_on_sonic_rs(workspace_root: &str) {
    let violations = json_library_violations(workspace_root);
    assert!(
        violations.is_empty(),
        "JSON must be read and written by sonic-rs alone; remove what brings another JSON library or its wrappers in:\n{}",
        violations.join("\n")
    );
}
