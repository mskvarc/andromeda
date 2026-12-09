//! What the `use` declarations of one Rust source bind, so a gate reads a path
//! written under an imported, renamed or glob-imported name as the full path it
//! stands for.

use crate::source_scan::item_is_test_only;
use std::collections::BTreeMap;
use syn::{
    File,
    Item,
    ItemUse,
    UseTree,
    visit::{Visit, visit_item},
};

/// Whether the imports of test-only items count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TestCode {
    /// Test-only items bind nothing: the gate reads production code.
    Skipped,
    /// Test-only items bind names like any other: the gate reads every item.
    Included,
}

/// What the imports of one source bind.
#[derive(Debug, Default)]
pub(crate) struct Imports {
    /// The full path each name a `use` binds stands for.
    named: BTreeMap<String, Vec<String>>,
    /// The module each glob import reads every name from.
    globs: Vec<Vec<String>>,
}

impl Imports {
    /// The names `syntax` binds, counting the imports of test-only items as
    /// `tests` says.
    pub(crate) fn of(syntax: &File, tests: TestCode) -> Imports {
        let mut reader = ImportReader {
            imports: Imports::default(),
            tests,
        };
        reader.visit_file(syntax);
        reader.imports
    }

    /// Record every name `tree` binds below `prefix`.
    fn record(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.record(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) if name.ident == "self" => {
                if let Some(module) = prefix.last() {
                    self.named.insert(module.clone(), prefix.clone());
                }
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
    pub(crate) fn readings(&self, segments: &[String]) -> Vec<Vec<String>> {
        let through_import = segments
            .split_first()
            .and_then(|(first, rest)| self.named.get(first).map(|full| [full.as_slice(), rest].concat()));
        let through_globs = self.globs.iter().map(|module| [module.as_slice(), segments].concat());
        [segments.to_vec()].into_iter().chain(through_import).chain(through_globs).collect()
    }
}

/// Collects the imports of one source into an [`Imports`].
struct ImportReader {
    /// The names bound so far.
    imports: Imports,
    /// Whether test-only items are read.
    tests: TestCode,
}

impl<'ast> Visit<'ast> for ImportReader {
    fn visit_item(&mut self, item: &'ast Item) {
        if self.tests == TestCode::Skipped && item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.imports.record(&item.tree, &mut Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use crate::source_imports::{Imports, TestCode};
    use pretty_assertions::assert_eq;

    fn readings(source: &str, tests: TestCode, segments: &[&str]) -> Vec<Vec<String>> {
        let syntax = syn::parse_file(source).unwrap_or_else(|error| panic!("fixture parses: {error}"));
        let segments: Vec<String> = segments.iter().map(|segment| (*segment).to_owned()).collect();
        Imports::of(&syntax, tests).readings(&segments)
    }

    fn path(segments: &[&str]) -> Vec<String> {
        segments.iter().map(|segment| (*segment).to_owned()).collect()
    }

    #[test]
    fn a_name_reads_as_itself_and_as_the_path_its_import_binds() {
        assert_eq!(
            readings("use reqwest::Client;", TestCode::Included, &["Client", "new"]),
            vec![path(&["Client", "new"]), path(&["reqwest", "Client", "new"])]
        );
    }

    #[test]
    fn a_rename_binds_the_new_name_to_the_original_path() {
        assert_eq!(
            readings("use reqwest::Client as Http;", TestCode::Included, &["Http"]),
            vec![path(&["Http"]), path(&["reqwest", "Client"])]
        );
    }

    #[test]
    fn a_self_import_binds_the_module_name_to_its_full_path() {
        let source = "use tokio::{spawn as go, task::{self, JoinSet}};";
        assert_eq!(
            readings(source, TestCode::Skipped, &["task", "JoinSet"]),
            vec![path(&["task", "JoinSet"]), path(&["tokio", "task", "JoinSet"])]
        );
        assert_eq!(
            readings(source, TestCode::Skipped, &["JoinSet", "new"]),
            vec![path(&["JoinSet", "new"]), path(&["tokio", "task", "JoinSet", "new"])]
        );
        assert_eq!(readings(source, TestCode::Skipped, &["go"]), vec![path(&["go"]), path(&["tokio", "spawn"])]);
        assert_eq!(readings(source, TestCode::Skipped, &["spawn"]), vec![path(&["spawn"])]);
    }

    #[test]
    fn a_glob_reads_a_name_from_its_module() {
        assert_eq!(
            readings("use axum::extract::*;", TestCode::Included, &["Json"]),
            vec![path(&["Json"]), path(&["axum", "extract", "Json"])]
        );
    }

    #[test]
    fn a_grouped_import_binds_each_leaf() {
        assert_eq!(
            readings("use axum::{Router, extract::State};", TestCode::Included, &["State"]),
            vec![path(&["State"]), path(&["axum", "extract", "State"])]
        );
    }

    #[test]
    fn an_import_in_a_test_module_binds_only_when_test_code_counts() {
        let source = "#[cfg(test)]\nmod tests {\n    use axum::Json;\n}\n";
        assert_eq!(readings(source, TestCode::Skipped, &["Json"]), vec![path(&["Json"])]);
        assert_eq!(readings(source, TestCode::Included, &["Json"]), vec![path(&["Json"]), path(&["axum", "Json"])]);
    }

    #[test]
    fn a_test_only_import_item_binds_only_when_test_code_counts() {
        let source = "#[cfg(test)] use tokio::spawn as go;";
        assert_eq!(readings(source, TestCode::Skipped, &["go"]), vec![path(&["go"])]);
        assert_eq!(readings(source, TestCode::Included, &["go"]), vec![path(&["go"]), path(&["tokio", "spawn"])]);
    }
}
