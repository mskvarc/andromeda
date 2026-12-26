//! Every percent-encoding the broker writes or reads goes through `pct`.
//!
//! A query string is checked by one pass and read by another, digested into a page
//! pointer and written again for a context source. Two decoders that differ on one byte
//! would let a value pass a check it should fail, and two encoders would spell one query
//! in two ways. So no broker source names a crate made for encoding other than `pct`, a
//! method of `url::Url` that takes or gives decoded text, or an extractor of axum that
//! decodes a query string or a form.
//!
//! The libraries below the broker keep their own encoders: `url` reads the URLs it parses,
//! axum decodes the parameters of a path, and `urn-rs` writes the parts of a URN. A setter
//! of `url::Url`, such as `set_path`, takes text that `pct` has encoded. Whether it was is
//! more than a source shows, so the gate does not tell. An escape written by hand is found
//! where one format string writes the `%` and both digits.

use crate::{
    source_imports::{Imports, TestCode},
    source_scan::{collect_use_paths, is_broker_production, workspace_sources},
    test_only::{impl_item_is_test_only, item_is_test_only},
};
use proc_macro2::{Ident, TokenStream, TokenTree};
use std::path::Path;
use syn::{
    File,
    ImplItem,
    Item,
    ItemUse,
    Lit,
    Macro,
    ext::IdentExt,
    spanned::Spanned,
    visit::{Visit, visit_impl_item, visit_item, visit_item_use, visit_lit, visit_macro, visit_path},
};

/// The package of the gates, which name what they forbid and are no part of the broker.
const GATES: &str = "crates/andromeda-architecture-checks/";

/// The names that bring another encoder in: the crates, and the methods of `url::Url` that
/// encode or decode.
const OTHER_ENCODERS: &[&str] = &[
    "form_urlencoded",
    "parse_with_params",
    "path_segments_mut",
    "percent_encoding",
    "query_pairs",
    "query_pairs_mut",
    "serde_html_form",
    "serde_qs",
    "serde_urlencoded",
    "urlencoding",
];

/// The extractors of axum that decode a query string or a form themselves.
const DECODING_EXTRACTORS: &[&[&str]] = &[&["axum", "Form"], &["axum", "extract", "Form"], &["axum", "extract", "Query"]];

/// Assert that no broker production source encodes or decodes percent-encoding with
/// anything but `pct`.
///
/// # Panics
///
/// Panics when a source does, or when a source cannot be read or parsed.
pub fn assert_percent_encoding_goes_through_pct(workspace_root: &str) {
    let violations = workspace_sources(Path::new(workspace_root))
        .iter()
        .filter(|source| is_held(&source.workspace_path))
        .flat_map(|source| source_violations(&source.workspace_path, &source.syntax))
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "percent-encoding is written or read outside pct; read a query string with pct::form or decoded_pairs, write one with pct::form::Serializer, and give a Url its query and path already encoded:\n{}",
        violations.join("\n")
    );
}

/// Whether the source at a workspace-relative path is broker production code the rule
/// holds.
fn is_held(path: &str) -> bool {
    is_broker_production(path) && !path.starts_with(GATES)
}

/// The violations in the production source at `workspace_path`, each as `path:line: what`.
fn source_violations(workspace_path: &str, syntax: &File) -> Vec<String> {
    let imports = Imports::of(syntax, TestCode::Skipped);
    let mut finder = EncoderFinder {
        path: workspace_path,
        imports: &imports,
        violations: Vec::new(),
    };
    finder.visit_file(syntax);
    finder.violations
}

/// Finds the names of other encoders in one production source, outside test-only items.
struct EncoderFinder<'source> {
    /// Workspace-relative path of the source.
    path: &'source str,
    /// What the source's imports bind.
    imports: &'source Imports,
    /// The names found.
    violations: Vec<String>,
}

/// Whether `text` is a format string that writes an octet as a `%` and two hexadecimal digits.
fn writes_an_escape(text: &str) -> bool {
    text.split("%{").skip(1).any(|rest| {
        rest.split_once('}')
            .is_some_and(|(argument, _)| argument.ends_with(":02X") || argument.ends_with(":02x"))
    })
}

impl EncoderFinder<'_> {
    /// Record `path` when it is one of [`DECODING_EXTRACTORS`].
    fn extractor(&mut self, path: &[String], line: usize) {
        if DECODING_EXTRACTORS.iter().any(|extractor| path == *extractor) {
            self.violations.push(format!("{}:{line}: names {}", self.path, path.join("::")));
        }
    }

    /// Record `text` when it writes escapes by hand.
    fn literal(&mut self, text: &str, line: usize) {
        if writes_an_escape(text) {
            self.violations.push(format!("{}:{line}: writes an escape by hand", self.path));
        }
    }

    /// Record every name of another encoder in the tokens of a macro call or definition,
    /// which syn leaves unparsed.
    fn macro_tokens(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => self.macro_tokens(group.stream()),
                TokenTree::Ident(ident) => self.visit_ident(&ident),
                TokenTree::Literal(literal) => self.literal(&literal.to_string(), literal.span().start().line),
                TokenTree::Punct(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for EncoderFinder<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if impl_item_is_test_only(item) {
            return;
        }
        visit_impl_item(self, item);
    }

    fn visit_ident(&mut self, ident: &Ident) {
        if OTHER_ENCODERS.iter().any(|name| ident.unraw() == name) {
            self.violations.push(format!("{}:{}: names {ident}", self.path, ident.span().start().line));
        }
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        let line = item.use_token.span.start().line;
        collect_use_paths(&item.tree, &mut Vec::new(), &mut |path| self.extractor(path, line));
        visit_item_use(self, item);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments = path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
        for reading in self.imports.readings(&segments) {
            self.extractor(&reading, path.span().start().line);
        }
        visit_path(self, path);
    }

    fn visit_lit(&mut self, literal: &'ast Lit) {
        if let Lit::Str(text) = literal {
            self.literal(&text.value(), text.span().start().line);
        }
        visit_lit(self, literal);
    }

    fn visit_macro(&mut self, invocation: &'ast Macro) {
        // clone: reading a token stream consumes it, and the syntax tree keeps its own
        self.macro_tokens(invocation.tokens.clone());
        visit_macro(self, invocation);
    }
}

#[cfg(test)]
mod tests {
    use crate::percent_encoding::{is_held, source_violations};
    use pretty_assertions::assert_eq;

    fn violations(source: &str) -> Vec<String> {
        source_violations("crates/andromeda-federation/src/forwarding_url.rs", &syn::parse_file(source).unwrap())
    }

    #[test]
    fn another_encoder_is_refused_in_any_spelling() {
        for source in [
            "use percent_encoding::percent_decode_str;",
            "use percent_encoding as escapes;",
            "use form_urlencoded::Serializer;",
            "use url::{Url, form_urlencoded};",
            "fn read(raw: &str) -> Page { serde_urlencoded::from_str(raw) }",
            "fn read(raw: &str) -> String { urlencoding::decode(raw) }",
            "fn ask(url: &mut Url) { url.query_pairs_mut().append_pair(\"a\", \"b\"); }",
            "fn asked(url: &Url) -> usize { url.query_pairs().count() }",
            "fn join(url: &mut Url) { url.path_segments_mut().unwrap().push(\"a\"); }",
            "fn join(url: &mut Url) { Url::path_segments_mut(url).unwrap().push(\"a\"); }",
            "fn show(url: &Url) -> String { format!(\"{:?}\", url.query_pairs()) }",
            "macro_rules! read { ($raw:expr) => { serde_urlencoded::from_str($raw) }; }",
            "fn read(raw: &str) -> Page { r#serde_urlencoded::from_str(raw) }",
            "fn ask(base: &str) -> Url { Url::parse_with_params(base, &[(\"a\", \"b\")]).unwrap() }",
            "use axum::extract::Query;",
            "use axum::{Form, Router};",
            "use axum::extract::*; async fn read(page: Query<Page>) {}",
            "fn read(axum::extract::Query(page): axum::extract::Query<Page>) {}",
            "use axum::extract; async fn read(page: extract::Query<Page>) {}",
            "fn escape(octet: u8) -> String { format!(\"%{octet:02X}\") }",
            "fn escape(out: &mut String, octet: u8) { write!(out, \"%{:02x}\", octet); }",
        ] {
            assert!(!violations(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn a_violation_names_its_line() {
        assert_eq!(
            violations("\nfn asked(url: &Url) -> usize {\n    url.query_pairs().count()\n}\n"),
            ["crates/andromeda-federation/src/forwarding_url.rs:3: names query_pairs"]
        );
    }

    #[test]
    fn pct_and_a_url_given_encoded_text_pass() {
        let source = "use pct::form; use url::Url; fn ask(url: &mut Url, query: &str) { url.set_query(Some(query)); url.set_path(\"/a\"); let _ = url.path_segments(); let _ = form::parse(query); let _ = format!(\"{octet:02X} is {share}%\"); }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn a_test_reads_with_whatever_it_likes() {
        let source = "#[cfg(test)] mod tests { use url::form_urlencoded; fn asked(url: &Url) -> usize { url.query_pairs().count() } }";
        assert_eq!(violations(source), [] as [String; 0]);
    }

    #[test]
    fn the_rule_holds_broker_production_code() {
        assert!(is_held("crates/andromeda-federation/src/forwarding_url.rs"));
        assert!(is_held("src/main.rs"));
        assert!(!is_held("crates/andromeda-architecture-checks/src/advisory_rulings/source_repository.rs"));
        assert!(!is_held("crates/andromeda-federation/src/block_answer_forwarding_tests.rs"));
        assert!(!is_held("tools/andromeda-test-suite/src/followed_link.rs"));
    }
}
