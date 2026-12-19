//! The source half of the gate: which names a Rust source may spell for JSON.

use crate::{
    json_library::forbidden::{
        BYTE_READER_OWNER,
        FORBIDDEN_LIBRARY,
        NAMESAKE_CRATES,
        SONIC_PRIVATE_OWNER,
        SONIC_PRIVATE_PREFIXES,
        names_a_byte_reader,
        names_a_json_wrapper,
        names_the_from_slice_function,
        names_the_raw_number,
    },
    source_imports::{Imports, TestCode},
    source_scan::{collect_use_paths, is_production_path},
    test_only::{is_test_only, item_is_test_only},
};
use syn::{
    File,
    ImplItemFn,
    Item,
    ItemUse,
    spanned::Spanned,
    visit::{Visit, visit_impl_item_fn, visit_item, visit_path},
};

/// What a path finder reports for a resolved path it refuses.
type Refusal = fn(&[String]) -> Option<&'static str>;

/// The violations in the Rust source `text` (parsed as `syntax`) at the
/// workspace-relative `path`, as `path:line: message`, in source order.
pub(super) fn source_violations(path: &str, text: &str, syntax: &File) -> Vec<String> {
    let mut violations = text_violations(path, text);
    violations.extend(PathFinder::read(syntax, TestCode::Included, json_wrapper));
    if is_production_path(path) {
        violations.extend(PathFinder::read(syntax, TestCode::Skipped, raw_number));
        let refusal = if path == BYTE_READER_OWNER {
            byte_reader_but_the_function
        } else {
            byte_reader
        };
        violations.extend(PathFinder::read(syntax, TestCode::Skipped, refusal));
    }
    violations.sort_by_key(|(line, _)| *line);
    violations.dedup();
    violations.into_iter().map(|(line, message)| format!("{path}:{line}: {message}")).collect()
}

/// The lines of `text` that name the forbidden library, in code, strings and
/// comments alike, or sonic-rs's private member names outside their owner.
fn text_violations(path: &str, text: &str) -> Vec<(usize, String)> {
    let may_speak_the_protocol = path == SONIC_PRIVATE_OWNER;
    text.lines()
        .enumerate()
        .flat_map(|(index, line)| {
            let mut found = Vec::new();
            if names_the_forbidden_library(line) {
                found.push((index + 1, format!("names {FORBIDDEN_LIBRARY}; JSON runs on sonic-rs")));
            }
            if !may_speak_the_protocol && let Some(prefix) = SONIC_PRIVATE_PREFIXES.iter().find(|prefix| line.contains(**prefix)) {
                found.push((
                    index + 1,
                    format!("spells the sonic-rs private member name {prefix}; only {SONIC_PRIVATE_OWNER} speaks that protocol"),
                ));
            }
            found
        })
        .collect()
}

/// Whether a word of `line` is, or contains, the forbidden library's name without being one of the crates that only
/// begin like it.
fn names_the_forbidden_library(line: &str) -> bool {
    line.split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .any(|word| word.contains(FORBIDDEN_LIBRARY) && !NAMESAKE_CRATES.contains(&word))
}

/// Why a resolved path is an axum or sqlx JSON wrapper.
fn json_wrapper(segments: &[String]) -> Option<&'static str> {
    names_a_json_wrapper(segments).then_some("runs the forbidden library inside; use the broker's own JSON body or column type")
}

/// Why a resolved path is sonic-rs's `RawNumber`.
fn raw_number(segments: &[String]) -> Option<&'static str> {
    names_the_raw_number(segments)
        .then_some("reads a quoted number as a number, which client JSON must not; read numbers through JsonNumber or a JsonTokens token")
}

/// Why a resolved path is a sonic-rs decode from bytes or from a reader.
fn byte_reader(segments: &[String]) -> Option<&'static str> {
    names_a_byte_reader(segments).then_some(
        "decodes bytes, which sonic-rs does not check for UTF-8 inside a string it skips or hands over raw; read the bytes with json_text, then sonic_rs::from_str or Deserializer::from_str",
    )
}

/// [`byte_reader`] without the `sonic_rs::from_slice` function, for the one source allowed to call it.
fn byte_reader_but_the_function(segments: &[String]) -> Option<&'static str> {
    if names_the_from_slice_function(segments) {
        None
    } else {
        byte_reader(segments)
    }
}

/// Finds the paths one [`Refusal`] refuses in one source.
struct PathFinder {
    /// What the source's imports bind.
    imports: Imports,
    /// Whether test-only items are read.
    tests: TestCode,
    /// The refusal applied to every resolved path.
    refusal: Refusal,
    /// The refused paths found, with their lines.
    sites: Vec<(usize, String)>,
}

impl PathFinder {
    /// The sites in `syntax` that `refusal` refuses, with the line and message of each.
    fn read(syntax: &File, tests: TestCode, refusal: Refusal) -> Vec<(usize, String)> {
        let mut finder = PathFinder {
            imports: Imports::of(syntax, tests),
            tests,
            refusal,
            sites: Vec::new(),
        };
        finder.visit_file(syntax);
        finder.sites
    }
}

impl<'ast> Visit<'ast> for PathFinder {
    fn visit_item(&mut self, item: &'ast Item) {
        if self.tests == TestCode::Skipped && item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_impl_item_fn(&mut self, member: &'ast ImplItemFn) {
        if self.tests == TestCode::Skipped && is_test_only(&member.attrs) {
            return;
        }
        visit_impl_item_fn(self, member);
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        let line = item.span().start().line;
        collect_use_paths(&item.tree, &mut Vec::new(), &mut |segments| {
            if let Some(reason) = (self.refusal)(segments) {
                self.sites.push((line, format!("imports {}, which {reason}", segments.join("::"))));
            }
        });
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments = path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
        let refused = self
            .imports
            .readings(&segments)
            .into_iter()
            .find_map(|reading| (self.refusal)(&reading).map(|reason| (reading, reason)));
        if let Some((reading, reason)) = refused {
            self.sites
                .push((path.span().start().line, format!("names {}, which {reason}", reading.join("::"))));
        }
        visit_path(self, path);
    }
}
