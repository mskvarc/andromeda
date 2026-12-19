//! Tells code that only test builds compile from code every other build
//! compiles too, for the guards that hold production code alone to a rule.
//!
//! Code is test-only when one of its `cfg` attributes admits no build without
//! the `test` configuration. A predicate is read with `test` off and every
//! other option unknown, so `test` and `all(test, unix)` are test-only, while
//! `any(test, feature = "test-support")`, `feature = "test-support"` and
//! `not(test)` are compiled outside tests and are production code.

use syn::{Attribute, Expr, ForeignItem, ImplItem, Item, Meta, Token, TraitItem, punctuated::Punctuated};

/// What a `cfg` predicate evaluates to in a build without the `test`
/// configuration, whatever the other configuration options are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutsideTests {
    /// The predicate holds in every such build.
    Holds,
    /// The predicate holds in none of them.
    Fails,
    /// The predicate turns on an option other than `test`.
    Depends,
}

impl OutsideTests {
    /// The outcome of `not` over a predicate with this outcome.
    const fn negated(self) -> OutsideTests {
        match self {
            OutsideTests::Holds => OutsideTests::Fails,
            OutsideTests::Fails => OutsideTests::Holds,
            OutsideTests::Depends => OutsideTests::Depends,
        }
    }

    /// The outcome of `all` over two operands: it fails when either fails and
    /// holds only when both hold.
    const fn and(self, other: OutsideTests) -> OutsideTests {
        match (self, other) {
            (OutsideTests::Fails, OutsideTests::Holds | OutsideTests::Fails | OutsideTests::Depends)
            | (OutsideTests::Holds | OutsideTests::Depends, OutsideTests::Fails) => OutsideTests::Fails,
            (OutsideTests::Holds, OutsideTests::Holds) => OutsideTests::Holds,
            (OutsideTests::Holds | OutsideTests::Depends, OutsideTests::Depends) | (OutsideTests::Depends, OutsideTests::Holds) => OutsideTests::Depends,
        }
    }
}

/// Whether code carrying these attributes is compiled only in test builds.
pub(crate) fn is_test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("cfg")
            && attribute
                .parse_args::<Meta>()
                .is_ok_and(|predicate| outside_tests(&predicate) == OutsideTests::Fails)
    })
}

/// Evaluate one configuration predicate with the `test` configuration off.
///
/// A predicate the compiler would refuse, such as `not` over two operands or
/// an operand list that does not parse, is read as depending on other options,
/// so it never makes code test-only.
fn outside_tests(predicate: &Meta) -> OutsideTests {
    match predicate {
        Meta::Path(option) if option.is_ident("test") => OutsideTests::Fails,
        Meta::Path(_) | Meta::NameValue(_) => OutsideTests::Depends,
        Meta::List(list) => {
            let Ok(operands) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
                return OutsideTests::Depends;
            };
            let outcomes = operands.iter().map(outside_tests);
            match list.path.get_ident().map(ToString::to_string).as_deref() {
                Some("all") => outcomes.fold(OutsideTests::Holds, OutsideTests::and),
                Some("any") => outcomes.map(OutsideTests::negated).fold(OutsideTests::Holds, OutsideTests::and).negated(),
                Some("not") if operands.len() == 1 => outcomes.fold(OutsideTests::Holds, OutsideTests::and).negated(),
                Some(_) | None => OutsideTests::Depends,
            }
        }
    }
}

/// Return from the enclosing function with the test-only answer for the first
/// listed variant of a `syn` enum that matches.
///
/// Expands to one `if let` per named variant, each returning [`is_test_only`]
/// over that variant's attributes. A `match` cannot express this: the `syn`
/// node enums are `#[non_exhaustive]`, so a `match` needs a catch-all arm whose
/// body would repeat every listed arm.
macro_rules! return_when_test_only {
    ($kind:ident, $node:expr, $($shape:ident),+ $(,)?) => {
        $(
            if let $kind::$shape(shape) = $node {
                return is_test_only(&shape.attrs);
            }
        )+
    };
}

/// Whether one item is compiled only in test builds.
///
/// An item shape not listed carries no attributes of its own, so nothing about
/// it can be test-only.
pub(crate) fn item_is_test_only(item: &Item) -> bool {
    return_when_test_only!(
        Item,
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

/// Whether an impl member is compiled only in test builds.
pub(crate) fn impl_item_is_test_only(item: &ImplItem) -> bool {
    return_when_test_only!(ImplItem, item, Const, Fn, Type, Macro);
    false
}

/// Whether a trait member is compiled only in test builds.
pub(crate) fn trait_item_is_test_only(item: &TraitItem) -> bool {
    return_when_test_only!(TraitItem, item, Const, Fn, Type, Macro);
    false
}

/// Whether an item of an `extern` block is compiled only in test builds.
pub(crate) fn foreign_item_is_test_only(item: &ForeignItem) -> bool {
    return_when_test_only!(ForeignItem, item, Fn, Static, Type, Macro);
    false
}

/// Whether an expression, such as an expression statement or an element of an
/// array, is compiled only in test builds.
pub(crate) fn expr_is_test_only(expression: &Expr) -> bool {
    return_when_test_only!(
        Expr, expression, Array, Assign, Async, Await, Binary, Block, Break, Call, Cast, Closure, Const, Continue, Field, ForLoop, Group, If, Index, Infer,
        Let, Lit, Loop, Macro, Match, MethodCall, Paren, Path, Range, RawAddr, Reference, Repeat, Return, Struct, Try, TryBlock, Tuple, Unary, Unsafe, While,
        Yield,
    );
    false
}

#[cfg(test)]
mod tests {
    use crate::test_only::{expr_is_test_only, is_test_only, item_is_test_only};
    use syn::{Attribute, Expr, Item, parse::Parser};

    /// The outer attributes of `text`, parsed as they are written.
    fn attributes(text: &str) -> Vec<Attribute> {
        Attribute::parse_outer.parse_str(text).unwrap()
    }

    #[test]
    fn a_cfg_on_test_alone_is_test_only() {
        assert!(is_test_only(&attributes("#[cfg(test)]")));
    }

    #[test]
    fn a_cfg_that_needs_test_and_another_option_is_test_only() {
        assert!(is_test_only(&attributes("#[cfg(all(test, unix))]")));
        assert!(is_test_only(&attributes("#[cfg(all(unix, all(test, feature = \"x\")))]")));
    }

    #[test]
    fn a_cfg_whose_every_alternative_needs_test_is_test_only() {
        assert!(is_test_only(&attributes("#[cfg(any(test, all(test, unix)))]")));
        assert!(is_test_only(&attributes("#[cfg(not(not(test)))]")));
    }

    #[test]
    fn one_test_only_cfg_among_several_makes_the_code_test_only() {
        assert!(is_test_only(&attributes("#[cfg(unix)]\n#[cfg(test)]")));
    }

    #[test]
    fn a_cfg_that_a_test_support_feature_satisfies_is_production_code() {
        assert!(!is_test_only(&attributes("#[cfg(any(test, feature = \"test-support\"))]")));
        assert!(!is_test_only(&attributes("#[cfg(feature = \"test-support\")]")));
    }

    #[test]
    fn a_cfg_that_excludes_test_builds_is_production_code() {
        assert!(!is_test_only(&attributes("#[cfg(not(test))]")));
        assert!(!is_test_only(&attributes("#[cfg(not(all(test, unix)))]")));
    }

    #[test]
    fn an_attribute_that_only_mentions_test_is_production_code() {
        assert!(!is_test_only(&attributes("#[cfg_attr(test, derive(Debug))]")));
        assert!(!is_test_only(&attributes("#[doc = \"test\"]")));
        assert!(!is_test_only(&attributes("#[cfg(feature = \"test\")]")));
    }

    #[test]
    fn a_predicate_the_compiler_refuses_is_production_code() {
        assert!(!is_test_only(&attributes("#[cfg(not(test, unix))]")));
        assert!(!is_test_only(&attributes("#[cfg(test(unix))]")));
    }

    #[test]
    fn an_item_and_an_expression_carry_their_cfg() {
        let item: Item = syn::parse_str("#[cfg(test)]\nfn probe() {}").unwrap();
        let expression: Expr = syn::parse_str("#[cfg(test)]\nprobe()").unwrap();
        let production: Expr = syn::parse_str("probe()").unwrap();
        assert!(item_is_test_only(&item));
        assert!(expr_is_test_only(&expression));
        assert!(!expr_is_test_only(&production));
    }
}
