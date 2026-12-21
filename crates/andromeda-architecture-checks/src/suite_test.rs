//! The tests of the black-box suite, each with the id it is known by.
//!
//! A test of the suite is a function of the suite package carrying a test
//! attribute (`#[test]`, `#[tokio::test]`, `#[gtest]`), or one that a
//! test-generating macro of the suite defines. A test-generating macro is a
//! `macro_rules!` whose body carries a test attribute. It takes the names of
//! the tests it defines from its caller, so an identifier with an id in one of
//! its invocations names one of those tests. A test whose name opens with no
//! id, such as a unit test of the suite's fixtures, is cited by nobody and is
//! not returned.

mod test_id;

use crate::{source_scan::sources_below, suite_test::test_id::SuiteTestId};
use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use std::{collections::BTreeSet, path::Path};
use syn::{
    File,
    ItemFn,
    ItemMacro,
    Macro,
    Meta,
    visit::{Visit, visit_item_fn, visit_item_macro, visit_macro},
};

/// The directories of the suite package, relative to the workspace root:
/// the tests, and the support library a test-generating macro may live in.
const SUITE_DIRECTORIES: [&str; 2] = ["tools/andromeda-test-suite/src", "tools/andromeda-test-suite/tests"];

/// A test of the suite with an id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SuiteTest {
    /// The id the test is known by.
    pub(crate) id: SuiteTestId,
    /// Workspace-relative path of the file that defines the test, or that
    /// invokes the macro defining it.
    pub(crate) path: String,
    /// One-based line the test's name is written on.
    pub(crate) line: usize,
    /// The test's function name.
    pub(crate) name: String,
}

impl SuiteTest {
    /// The test as `path:line: name`.
    pub(crate) fn report(&self) -> String {
        format!("{}:{}: {}", self.path, self.line, self.name)
    }
}

/// Every test of the suite with an id, ordered by id, path and line.
///
/// # Panics
///
/// Panics when a source of the suite cannot be listed, read or parsed, or when
/// no test is found, since a gate reading no test enforces nothing.
pub(crate) fn suite_tests(workspace_root: &Path) -> Vec<SuiteTest> {
    let sources = sources_below(workspace_root, &SUITE_DIRECTORIES);
    let parsed = sources
        .iter()
        .map(|source| (source.workspace_path.as_str(), &source.syntax))
        .collect::<Vec<_>>();
    let tests = tests_of(&parsed);
    assert!(!tests.is_empty(), "no test of the suite was found below {}", SUITE_DIRECTORIES.join(" or "));
    tests
}

/// The tests with an id that the parsed sources define, each given with its
/// workspace-relative path, ordered by id, path and line.
pub(crate) fn tests_of(sources: &[(&str, &File)]) -> Vec<SuiteTest> {
    let mut generating = TestGeneratingMacros::default();
    for (_, syntax) in sources {
        generating.visit_file(syntax);
    }
    let mut tests = sources
        .iter()
        .flat_map(|(path, syntax)| {
            let mut collector = TestCollector {
                path,
                generating: &generating.names,
                tests: Vec::new(),
            };
            collector.visit_file(syntax);
            collector.tests
        })
        .collect::<Vec<_>>();
    tests.sort();
    tests
}

/// Whether an attribute path names a test attribute, however it is
/// qualified: `test`, `tokio::test`, `gtest`, `::googletest::gtest`.
fn is_test_attribute(path: &syn::Path) -> bool {
    path.segments.last().is_some_and(|segment| segment.ident == "test" || segment.ident == "gtest")
}

/// Whether a token stream holds a test attribute at any depth.
fn holds_test_attribute(tokens: TokenStream) -> bool {
    let mut after_pound = false;
    tokens.into_iter().any(|token| {
        let found = match &token {
            TokenTree::Group(group) => {
                let is_test = after_pound
                    && group.delimiter() == Delimiter::Bracket
                    && syn::parse2::<Meta>(group.stream()).is_ok_and(|meta| is_test_attribute(meta.path()));
                is_test || holds_test_attribute(group.stream())
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => false,
        };
        after_pound = matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '#');
        found
    })
}

/// Collects the names of the `macro_rules!` whose body carries a test
/// attribute.
#[derive(Default)]
struct TestGeneratingMacros {
    /// The names found.
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for TestGeneratingMacros {
    fn visit_item_macro(&mut self, item: &'ast ItemMacro) {
        // clone: reading a token stream consumes it, and the syntax tree keeps its own
        if item.mac.path.is_ident("macro_rules")
            && let Some(name) = &item.ident
            && holds_test_attribute(item.mac.tokens.clone())
        {
            self.names.insert(name.to_string());
        }
        visit_item_macro(self, item);
    }
}

/// Collects the tests with an id that one parsed source defines.
struct TestCollector<'scan> {
    /// Workspace-relative path of the source.
    path: &'scan str,
    /// The names of the suite's test-generating macros.
    generating: &'scan BTreeSet<String>,
    /// The tests found.
    tests: Vec<SuiteTest>,
}

impl TestCollector<'_> {
    /// Record the test named by `ident` when its name opens with an id.
    fn record(&mut self, ident: &Ident) {
        let name = ident.to_string();
        if let Some(id) = SuiteTestId::of_test_name(&name) {
            self.tests.push(SuiteTest {
                id,
                path: self.path.to_owned(),
                line: ident.span().start().line,
                name,
            });
        }
    }

    /// Record every identifier with an id in the tokens of an invocation of a
    /// test-generating macro.
    fn record_generated(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => self.record_generated(group.stream()),
                TokenTree::Ident(ident) => self.record(&ident),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for TestCollector<'_> {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        if item.attrs.iter().any(|attribute| is_test_attribute(attribute.path())) {
            self.record(&item.sig.ident);
        }
        visit_item_fn(self, item);
    }

    fn visit_macro(&mut self, invocation: &'ast Macro) {
        if invocation
            .path
            .segments
            .last()
            .is_some_and(|segment| self.generating.contains(&segment.ident.to_string()))
        {
            // clone: reading a token stream consumes it, and the syntax tree keeps its own
            self.record_generated(invocation.tokens.clone());
        }
        visit_macro(self, invocation);
    }
}

#[cfg(test)]
mod tests {
    use crate::suite_test::tests_of;
    use pretty_assertions::assert_eq;
    use syn::File;

    fn names(sources: &[(&str, &str)]) -> Vec<String> {
        let parsed = sources
            .iter()
            .map(|(path, text)| (*path, syn::parse_file(text).unwrap()))
            .collect::<Vec<(&str, File)>>();
        let borrowed = parsed.iter().map(|(path, syntax)| (*path, syntax)).collect::<Vec<_>>();
        tests_of(&borrowed).into_iter().map(|test| test.name).collect()
    }

    #[test]
    fn a_function_carrying_a_test_attribute_is_a_test_however_the_attribute_is_qualified() {
        let source = "
            #[gtest]
            #[tokio::test]
            async fn n_ent_cre_0001_first() -> Result<()> { Ok(()) }
            #[::googletest::gtest]
            async fn n_ent_cre_0002_second() -> Result<()> { Ok(()) }
            #[test]
            fn n_ent_cre_0003_third() {}
        ";
        assert_eq!(
            names(&[("tests/ngsi_ld/a.rs", source)]),
            ["n_ent_cre_0001_first", "n_ent_cre_0002_second", "n_ent_cre_0003_third"]
        );
    }

    #[test]
    fn a_function_without_a_test_attribute_or_without_an_id_is_no_test() {
        let source = "
            async fn n_ent_cre_0001_a_helper() -> Result<()> { Ok(()) }
            #[gtest]
            fn keeping_leaves_only_the_named_attributes() {}
        ";
        assert_eq!(names(&[("tests/ngsi_ld/a.rs", source)]), Vec::<String>::new());
    }

    #[test]
    fn a_test_a_macro_defines_is_read_from_the_invocation_in_any_file() {
        let definition = "
            macro_rules! both_contexts {
                ($run:ident, $default:ident, $user:ident) => {
                    #[::googletest::gtest]
                    #[::tokio::test]
                    async fn $default() -> Result<()> { $run(Default).await }
                    #[::googletest::gtest]
                    #[::tokio::test]
                    async fn $user() -> Result<()> { $run(User).await }
                };
            }
        ";
        let invocation = "both_contexts!(run, iop_001_01_01_01_with_default_context, iop_001_01_01_02_with_user_context);";
        assert_eq!(
            names(&[
                ("tests/interoperability/scenario.rs", definition),
                ("tests/interoperability/case.rs", invocation)
            ]),
            ["iop_001_01_01_01_with_default_context", "iop_001_01_01_02_with_user_context"]
        );
    }

    #[test]
    fn the_identifiers_of_a_macro_that_defines_no_test_name_no_test() {
        let source = "
            macro_rules! call { ($function:ident) => { $function() }; }
            fn probe() { call!(n_ent_cre_0001_a_helper); }
        ";
        assert_eq!(names(&[("tests/ngsi_ld/a.rs", source)]), Vec::<String>::new());
    }
}
