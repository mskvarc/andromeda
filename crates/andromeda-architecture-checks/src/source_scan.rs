//! Shared file discovery and Rust-source parsing for source-based guards.

use std::{
    fs,
    path::{Path, PathBuf},
};
use syn::{Attribute, File, ImplItem, Item, UseTree};
use walkdir::{DirEntry, WalkDir};

/// The directories holding one workspace package per subdirectory: the broker
/// crates and the tooling packages.
pub(crate) const PACKAGE_DIRECTORIES: [&str; 2] = ["crates", "tools"];

/// The directories holding the workspace's Rust sources: the root package's
/// `src/` and every package directory.
const SOURCE_DIRECTORIES: [&str; 3] = ["src", PACKAGE_DIRECTORIES[0], PACKAGE_DIRECTORIES[1]];

/// The package of the black-box test suite. Its library is test support that
/// reaches the broker only over the network and depends on no broker crate, so
/// a rule whose remedy is a broker crate (the lexicon's time types, the
/// configuration crate, the typed entity model, the problem-details wording)
/// does not reach it.
const BLACK_BOX_SUITE: &str = "tools/andromeda-test-suite/";

/// A parsed Rust source file and its workspace-relative path.
pub(crate) struct RustSource {
    /// Absolute path used to resolve external modules.
    absolute_path: PathBuf,
    /// Parsed syntax tree.
    pub(crate) syntax: File,
    /// The source text the syntax tree was parsed from.
    pub(crate) text: String,
    /// Workspace-relative path with forward slashes.
    pub(crate) workspace_path: String,
}

impl RustSource {
    /// Whether the source belongs to the black-box test suite package.
    pub(crate) fn is_black_box_suite(&self) -> bool {
        self.workspace_path.starts_with(BLACK_BOX_SUITE)
    }
}

/// Whether the source at a workspace-relative path is production code: not the
/// black-box suite, an integration test, a build script or a `*tests.rs` file.
pub(crate) fn is_production_path(workspace_path: &str) -> bool {
    !workspace_path.starts_with(BLACK_BOX_SUITE)
        && !workspace_path.contains("/tests/")
        && !is_build_script(workspace_path)
        && !workspace_path.ends_with("tests.rs")
}

/// Read and parse every Rust source below the workspace production roots.
///
/// A file that cannot be read or does not parse leaves every invariant the
/// guards check unverified for that file, so the scan fails with each failing
/// path named rather than returning a silently smaller tree.
///
/// # Panics
///
/// Panics when a discovered source cannot be read or does not parse as Rust.
pub(crate) fn workspace_sources(workspace_root: &Path) -> Vec<RustSource> {
    let paths = source_tree_paths(workspace_root);
    let mut unreadable = Vec::new();
    let mut sources = Vec::new();
    for path in &paths {
        if let Some(source) = parse_source(workspace_root, path, &mut unreadable) {
            sources.push(source);
        }
    }
    assert!(unreadable.is_empty(), "workspace sources could not be scanned:\n{}", unreadable.join("\n"));
    let excluded = sources.iter().flat_map(test_only_external_modules).collect::<Vec<_>>();
    sources.retain(|source| {
        !is_test_only(&source.syntax.attrs)
            && !excluded
                .iter()
                .any(|excluded_path| source.absolute_path == *excluded_path || source.absolute_path.starts_with(excluded_path))
    });
    sources
}

/// Read and parse every Rust source of the workspace, test code included.
///
/// Unlike [`workspace_sources`], nothing is filtered: integration tests,
/// test-only modules and build scripts are all returned, for a guard whose rule
/// holds for test code as much as for production code.
///
/// # Panics
///
/// Panics when a discovered source cannot be read or does not parse as Rust.
pub(crate) fn every_workspace_source(workspace_root: &Path) -> Vec<RustSource> {
    let mut paths = ["build.rs", "tests"]
        .into_iter()
        .chain(SOURCE_DIRECTORIES)
        .flat_map(|root| {
            let path = workspace_root.join(root);
            if path.is_file() { vec![path] } else { file_paths(&path, is_rust_source) }
        })
        .collect::<Vec<_>>();
    paths.sort();
    let mut unreadable = Vec::new();
    let sources = paths
        .iter()
        .filter_map(|path| parse_source(workspace_root, path, &mut unreadable))
        .collect::<Vec<_>>();
    assert!(unreadable.is_empty(), "workspace sources could not be scanned:\n{}", unreadable.join("\n"));
    sources
}

/// Every Rust source below `src/` and the package directories, ordered by
/// path, test code included.
///
/// # Panics
///
/// Panics when a directory below one of them cannot be listed.
pub(crate) fn source_tree_paths(workspace_root: &Path) -> Vec<PathBuf> {
    let mut paths = SOURCE_DIRECTORIES
        .into_iter()
        .flat_map(|directory| file_paths(&workspace_root.join(directory), is_rust_source))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

/// Whether a file is a Rust source.
pub(crate) fn is_rust_source(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
}

/// Whether a workspace-relative path is a package's build script: a file named
/// exactly `build.rs` at the workspace root or directly in a package directory.
///
/// A module whose name only ends in `build`, such as `ewkb_build.rs`, or a
/// `build.rs` below a package's `src/` is production code.
pub(crate) fn is_build_script(workspace_path: &str) -> bool {
    match workspace_path.split('/').collect::<Vec<_>>().as_slice() {
        ["build.rs"] => true,
        [directory, _package, "build.rs"] => PACKAGE_DIRECTORIES.contains(directory),
        [..] => false,
    }
}

/// Whether a workspace-relative path is a production source of the broker:
/// below the `src/` of a broker package or of the binary, and no test module.
///
/// Integration tests, benchmarks, examples and build scripts lie outside those
/// trees, and the tooling packages are clients of the broker, not the broker.
pub(crate) fn is_broker_production(workspace_path: &str) -> bool {
    let in_source_tree = match workspace_path.split('/').collect::<Vec<_>>().as_slice() {
        ["src", ..] | ["crates", _, "src", ..] => true,
        [..] => false,
    };
    in_source_tree && !workspace_path.contains("/tests/") && !workspace_path.ends_with("tests.rs")
}

/// Recursively discover every file below one directory that `wanted` selects,
/// ordered by path.
///
/// A directory that does not exist holds no files. One that exists but cannot
/// be listed fails the guard that asked for it: a scan that quietly skips a
/// subtree reads as enforcement while providing none.
///
/// # Panics
///
/// Panics when a directory below `root` cannot be listed.
pub(crate) fn file_paths(root: &Path, wanted: fn(&Path) -> bool) -> Vec<PathBuf> {
    if !root.exists() {
        return Vec::new();
    }
    let mut unreadable = Vec::new();
    let mut paths = WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_map(|entry| entry.inspect_err(|error| unreadable.push(error.to_string())).ok())
        .filter(|entry| !entry.file_type().is_dir() && wanted(entry.path()))
        .map(DirEntry::into_path)
        .collect::<Vec<_>>();
    assert!(
        unreadable.is_empty(),
        "the source tree below {} could not be listed:\n{}",
        root.display(),
        unreadable.join("\n")
    );
    paths.sort();
    paths
}

/// Whether an item is compiled only when the `test` configuration is active.
pub(crate) fn is_test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("cfg")
            && quote::ToTokens::to_token_stream(&attribute.meta)
                .to_string()
                .split(|character: char| !character.is_alphanumeric() && character != '_')
                .any(|token| token == "test")
    })
}

/// Return from the enclosing function with the test-only answer for the first
/// listed item shape that matches.
///
/// Expands to one `if let` per named `syn::Item` variant, each returning
/// [`is_test_only`] over that variant's attributes. A `match` cannot express
/// this: `syn::Item` is `#[non_exhaustive]`, so it needs a catch-all arm whose
/// body would repeat every listed arm.
macro_rules! return_when_test_only {
    ($item:expr, $($shape:ident),+ $(,)?) => {
        $(
            if let Item::$shape(shape) = $item {
                return is_test_only(&shape.attrs);
            }
        )+
    };
}

/// Whether one inline item is compiled only when the `test` configuration is active.
///
/// An item shape not listed carries no attributes of its own, so nothing about
/// it can be test-only.
pub(crate) fn item_is_test_only(item: &Item) -> bool {
    return_when_test_only!(
        item,
        Const,
        Enum,
        ExternCrate,
        Fn,
        ForeignMod,
        Impl,
        Macro,
        Mod,
        Static,
        Struct,
        Trait,
        TraitAlias,
        Type,
        Union,
        Use,
    );
    false
}

/// Whether an impl member is compiled only when the `test` configuration is
/// active.
///
/// `syn::ImplItem` is `#[non_exhaustive]`, so the shapes that carry attributes
/// are tested one by one; any other shape carries none and is never test-only.
pub(crate) fn impl_item_is_test_only(item: &ImplItem) -> bool {
    if let ImplItem::Const(member) = item {
        return is_test_only(&member.attrs);
    }
    if let ImplItem::Fn(member) = item {
        return is_test_only(&member.attrs);
    }
    if let ImplItem::Type(member) = item {
        return is_test_only(&member.attrs);
    }
    if let ImplItem::Macro(member) = item {
        return is_test_only(&member.attrs);
    }
    false
}

/// Call `found` with the full segment list of every path a `use` tree imports.
pub(crate) fn collect_use_paths(tree: &UseTree, prefix: &mut Vec<String>, found: &mut impl FnMut(&[String])) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_use_paths(&path.tree, prefix, found);
            prefix.pop();
        }
        UseTree::Name(name) => {
            prefix.push(name.ident.to_string());
            found(prefix);
            prefix.pop();
        }
        UseTree::Rename(rename) => {
            prefix.push(rename.ident.to_string());
            found(prefix);
            prefix.pop();
        }
        UseTree::Glob(_) => found(prefix),
        UseTree::Group(group) => {
            for item in &group.items {
                collect_use_paths(item, prefix, found);
            }
        }
    }
}

/// Read and parse one source, retaining a stable workspace-relative identity.
///
/// A file that cannot be read or does not parse yields no source and one
/// message in `unreadable`, so the caller fails with every failing path named
/// rather than with the first.
fn parse_source(workspace_root: &Path, path: &Path, unreadable: &mut Vec<String>) -> Option<RustSource> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            unreadable.push(format!("{} could not be read: {error}", path.display()));
            return None;
        }
    };
    let syntax = match syn::parse_file(&source) {
        Ok(syntax) => syntax,
        Err(error) => {
            unreadable.push(format!("{} does not parse as Rust: {error}", path.display()));
            return None;
        }
    };
    let workspace_path = path.strip_prefix(workspace_root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    Some(RustSource {
        absolute_path: path.to_path_buf(),
        syntax,
        text: source,
        workspace_path,
    })
}

/// Resolve every external module declared behind a test-only configuration.
fn test_only_external_modules(source: &RustSource) -> Vec<PathBuf> {
    source
        .syntax
        .items
        .iter()
        .flat_map(|item| {
            let Item::Mod(module) = item else {
                return Vec::new();
            };
            if module.content.is_some() || !is_test_only(&module.attrs) {
                return Vec::new();
            }
            let parent = source.absolute_path.parent().unwrap_or(Path::new(""));
            let file_name = source.absolute_path.file_name().and_then(|name| name.to_str());
            let base = match file_name {
                Some("lib.rs" | "main.rs" | "mod.rs") | None => parent.to_path_buf(),
                Some(_) => parent.join(source.absolute_path.file_stem().unwrap_or_default()),
            };
            vec![base.join(format!("{}.rs", module.ident)), base.join(module.ident.to_string())]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::source_scan::{is_broker_production, is_build_script, is_production_path};

    #[test]
    fn a_build_rs_at_the_workspace_root_or_a_package_root_is_a_build_script() {
        assert!(is_build_script("build.rs"));
        assert!(is_build_script("crates/andromeda-broker-composition/build.rs"));
        assert!(is_build_script("tools/andromeda-sql/build.rs"));
    }

    #[test]
    fn a_module_whose_name_ends_in_build_is_no_build_script() {
        assert!(!is_build_script("crates/andromeda-postgresql-encoding/src/ewkb_build.rs"));
        assert!(!is_build_script("crates/andromeda-postgresql-maintenance/src/rowstore_rebuild.rs"));
        assert!(!is_build_script("crates/andromeda-spatial-index/src/partitioned_rtree/rebuild.rs"));
    }

    #[test]
    fn the_source_trees_of_the_broker_packages_and_the_binary_are_broker_production() {
        assert!(is_broker_production("crates/andromeda-federation/src/lib.rs"));
        assert!(is_broker_production("crates/andromeda-delivery/src/mqtt/dial.rs"));
        assert!(is_broker_production("src/main.rs"));
    }

    #[test]
    fn tests_benchmarks_build_scripts_and_tooling_are_no_broker_production() {
        assert!(!is_broker_production("crates/andromeda-http-server/src/execution/bounds_tests.rs"));
        assert!(!is_broker_production("crates/andromeda-tenancy/src/runtime/tests/flight.rs"));
        assert!(!is_broker_production("crates/andromeda-http-entity/tests/jsonld_rejection.rs"));
        assert!(!is_broker_production("crates/andromeda-subscription/benches/subscription_matching/reload.rs"));
        assert!(!is_broker_production("crates/andromeda-broker-composition/build.rs"));
        assert!(!is_broker_production("tools/andromeda-test-suite/src/broker.rs"));
        assert!(!is_broker_production("tools/andromeda-upgrade-tests/src/lib.rs"));
    }

    #[test]
    fn a_build_rs_below_a_package_source_tree_is_no_build_script() {
        assert!(!is_build_script("crates/andromeda-broker-composition/src/build.rs"));
        assert!(!is_build_script("src/build.rs"));
        assert!(!is_build_script("docs/andromeda/build.rs"));
    }

    #[test]
    fn a_library_source_is_production_code() {
        assert!(is_production_path("crates/andromeda-entity/src/lib.rs"));
        assert!(is_production_path("src/main.rs"));
        assert!(is_production_path("tools/andromeda-sql/src/squawk.rs"));
    }

    #[test]
    fn a_test_suite_source_an_integration_test_a_build_script_and_a_tests_file_are_not_production_code() {
        assert!(!is_production_path("tools/andromeda-test-suite/src/broker.rs"));
        assert!(!is_production_path("crates/andromeda-entity/tests/read.rs"));
        assert!(!is_production_path("crates/andromeda-entity/build.rs"));
        assert!(!is_production_path("crates/andromeda-entity/src/batch/tests.rs"));
        assert!(!is_production_path("crates/andromeda-entity/src/bounds_tests.rs"));
    }
}
