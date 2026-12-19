//! The production-line measure of the length rule: every line of a source
//! that lies outside the code only test builds compile.
//!
//! Test-only code is left out wherever it sits in the file: an item, a member
//! of an impl, trait or `extern` block, a field, an enum variant, a field of a
//! struct expression, a match arm, a statement or an expression. Each covers
//! the lines from its first token to its last, its outer attributes and doc
//! comments included. Blank lines and comments outside such code count, so a
//! file whose only test-only code is its closing test module is measured to
//! the line before that module.

use crate::test_only::{expr_is_test_only, foreign_item_is_test_only, impl_item_is_test_only, is_test_only, item_is_test_only, trait_item_is_test_only};
use std::ops::RangeInclusive;
use syn::{
    Arm,
    Expr,
    Field,
    FieldValue,
    File,
    ForeignItem,
    ImplItem,
    Item,
    Local,
    StmtMacro,
    TraitItem,
    Variant,
    spanned::Spanned,
    visit::{self, Visit},
};

/// The number of lines of `text` that lie outside its test-only code.
///
/// `syntax` is `text` parsed, with span locations. A file that is test-only as
/// a whole, through an inner `#![cfg(test)]`, has no production lines.
pub(super) fn production_line_count(syntax: &File, text: &str) -> usize {
    if is_test_only(&syntax.attrs) {
        return 0;
    }
    let mut test_only = TestOnlyLines::default();
    test_only.visit_file(syntax);
    text.lines().count().saturating_sub(test_only.covered_line_count())
}

/// The line ranges of the test-only code found in one file, one range per
/// node, in the order the nodes were met.
#[derive(Debug, Default)]
struct TestOnlyLines {
    /// The 1-based first and last line of each test-only node.
    ranges: Vec<RangeInclusive<usize>>,
}

impl TestOnlyLines {
    /// Record the lines one test-only node spans.
    fn record(&mut self, node: &impl Spanned) {
        let span = node.span();
        self.ranges.push(span.start().line..=span.end().line);
    }

    /// The number of lines at least one recorded range covers.
    ///
    /// Two test-only nodes can share a line, as a field and the next one
    /// written on the line where the first ends, so the ranges are merged and
    /// a shared line is left out once.
    fn covered_line_count(mut self) -> usize {
        self.ranges.sort_by_key(|range| *range.start());
        let (covered, _) = self.ranges.iter().fold((0, 1), |(covered, first_uncovered), range| {
            let first = (*range.start()).max(first_uncovered);
            if *range.end() < first {
                (covered, first_uncovered)
            } else {
                (covered + range.end() - first + 1, range.end() + 1)
            }
        });
        covered
    }
}

/// Implement [`Visit`] for [`TestOnlyLines`]: each listed method records the
/// node when the paired test reads it as test-only, and walks into it
/// otherwise, so test-only code nested in production code is found at any
/// depth and nothing inside a recorded node is recorded again.
macro_rules! record_test_only_nodes {
    ($($visit:ident($node:ty) => $test_only:expr;)+) => {
        impl<'ast> Visit<'ast> for TestOnlyLines {
            $(
                fn $visit(&mut self, node: &'ast $node) {
                    if $test_only(node) {
                        self.record(node);
                    } else {
                        visit::$visit(self, node);
                    }
                }
            )+
        }
    };
}

record_test_only_nodes! {
    visit_item(Item) => item_is_test_only;
    visit_impl_item(ImplItem) => impl_item_is_test_only;
    visit_trait_item(TraitItem) => trait_item_is_test_only;
    visit_foreign_item(ForeignItem) => foreign_item_is_test_only;
    visit_expr(Expr) => expr_is_test_only;
    visit_field(Field) => |field: &Field| is_test_only(&field.attrs);
    visit_variant(Variant) => |variant: &Variant| is_test_only(&variant.attrs);
    visit_field_value(FieldValue) => |value: &FieldValue| is_test_only(&value.attrs);
    visit_arm(Arm) => |arm: &Arm| is_test_only(&arm.attrs);
    visit_local(Local) => |binding: &Local| is_test_only(&binding.attrs);
    visit_stmt_macro(StmtMacro) => |invocation: &StmtMacro| is_test_only(&invocation.attrs);
}

#[cfg(test)]
mod tests {
    use crate::god_file::production_lines::production_line_count;
    use pretty_assertions::assert_eq;

    /// The production-line count of `text`.
    fn count(text: &str) -> usize {
        production_line_count(&syn::parse_file(text).unwrap(), text)
    }

    #[test]
    fn a_file_without_test_code_is_measured_whole() {
        assert_eq!(count("const A: u8 = 1;\n\n// a comment counts\nconst B: u8 = 2;\n"), 4);
    }

    #[test]
    fn a_file_whose_only_test_code_is_its_closing_test_module_is_measured_to_that_module() {
        assert_eq!(
            count("const A: u8 = 1;\nconst B: u8 = 2;\n#[cfg(test)]\nmod tests {\n    fn probe() {}\n}\n"),
            2
        );
    }

    #[test]
    fn a_test_module_declared_high_up_leaves_the_lines_below_it_counted() {
        assert_eq!(count("const A: u8 = 1;\n#[cfg(test)]\nmod tests;\nconst B: u8 = 2;\nconst C: u8 = 3;\n"), 3);
    }

    #[test]
    fn the_doc_comment_of_a_test_only_item_is_left_out_with_it() {
        assert_eq!(count("const A: u8 = 1;\n/// The probe.\n#[cfg(test)]\nfn probe() {}\nconst B: u8 = 2;\n"), 2);
    }

    #[test]
    fn a_test_only_field_variant_and_member_are_left_out() {
        let text = "\
struct Probe {
    kept: u8,
    #[cfg(test)]
    seen: u8,
}
enum Shape {
    Kept,
    #[cfg(test)]
    Seen,
}
impl Probe {
    #[cfg(test)]
    fn helper() {}
    fn kept(&self) -> u8 {
        self.kept
    }
}
";
        assert_eq!(count(text), 11);
    }

    #[test]
    fn a_test_only_statement_expression_and_arm_are_left_out() {
        let text = "\
fn run(shape: u8) -> u8 {
    #[cfg(test)]
    let probe = 1;
    #[cfg(test)]
    count();
    #[cfg(test)]
    trace!();
    match shape {
        #[cfg(test)]
        0 => 1,
        other => other,
    }
}
";
        assert_eq!(count(text), 5);
    }

    #[test]
    fn test_only_code_inside_a_production_module_is_left_out() {
        let text = "\
mod outer {
    const A: u8 = 1;
    #[cfg(test)]
    const B: u8 = 2;
}
";
        assert_eq!(count(text), 3);
    }

    #[test]
    fn a_line_two_test_only_items_share_is_left_out_once() {
        assert_eq!(count("#[cfg(test)]\nconst A: u8 = 1; #[cfg(test)]\nconst B: u8 = 2;\nconst C: u8 = 3;\n"), 1);
    }

    #[test]
    fn code_a_test_support_feature_compiles_is_counted() {
        assert_eq!(count("#[cfg(any(test, feature = \"test-support\"))]\nfn double() {}\n"), 2);
    }

    #[test]
    fn code_gated_on_test_and_another_option_is_left_out() {
        assert_eq!(count("const A: u8 = 1;\n#[cfg(all(test, unix))]\nfn probe() {}\n"), 1);
    }

    #[test]
    fn a_test_only_file_has_no_production_lines() {
        assert_eq!(count("#![cfg(test)]\nconst A: u8 = 1;\n"), 0);
    }
}
