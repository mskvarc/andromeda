//! The workspace-wide rule that a trait declares one capability.
//!
//! A trait that offers a menu of loosely related methods makes every
//! implementation and test double carry methods its callers never use. The
//! number of methods does not tell a menu from one capability: a port whose one
//! holder calls every method is one capability however many it declares. What
//! tells them apart is how much of the trait each holder uses.
//!
//! The gate measures every production trait with at least
//! [`MEASURED_METHOD_COUNT`] methods. A holder of one is a struct field or a
//! function parameter whose type is the trait as an object (`Arc<dyn T>`,
//! `Box<dyn T>`, `&dyn T`), as `impl T`, or as a type parameter bounded by it.
//! A field's calls are read across every `impl` block of its struct in its
//! package, a parameter's in its function's body, each through the holder or a
//! local bound to it.
//!
//! A holder that calls none of the trait's methods only passes the trait on, as
//! a dependency bundle or the broker composition does, and is not measured.
//! Every other holder that calls fewer than half of them fails, unless it is on
//! a baseline that can only shrink. Traits are told apart by name, and a call by
//! the name of the method it makes.

mod declared_traits;
mod held_calls;
mod holder_search;
mod holding_type;

use crate::{
    source_scan::{is_production_path, workspace_sources},
    trait_capability::{declared_traits::DeclaredTraits, holder_search::HolderSearch},
};
use std::{collections::BTreeSet, path::Path};
use syn::File;

/// The fewest methods a trait declares for its holders to be measured.
pub const MEASURED_METHOD_COUNT: usize = 6;

/// A holder that calls fewer than half of the methods of the trait it holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RefusedHolder {
    /// Workspace-relative path of the file that declares the holder.
    pub path: String,
    /// One-based line the holder is declared on.
    pub line: usize,
    /// `Struct.field`, or the function and its parameter, after the type or
    /// trait whose block declares the function, as in `Type::function(parameter)`.
    pub holder: String,
    /// The name of the trait held.
    pub trait_name: String,
    /// How many methods the trait declares.
    pub method_count: usize,
    /// The methods of the trait the holder calls, sorted.
    pub called: Vec<String>,
}

impl RefusedHolder {
    /// The baseline entry for this holder, `path: holder: Trait`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}: {}: {}", self.path, self.holder, self.trait_name)
    }

    /// The single-line report for this holder.
    #[must_use]
    pub fn report(&self) -> String {
        format!(
            "{}:{}: {} holds {} ({} methods) and calls {}: {}",
            self.path,
            self.line,
            self.holder,
            self.trait_name,
            self.method_count,
            self.called.len(),
            self.called.join(", ")
        )
    }
}

/// Every production holder that calls fewer than half of the methods of the
/// trait it holds, sorted.
///
/// # Panics
///
/// Panics when the workspace source tree cannot be read or parsed.
#[must_use]
pub fn refused_holders(workspace_root: &str) -> Vec<RefusedHolder> {
    let sources = workspace_sources(Path::new(workspace_root));
    let production = sources
        .iter()
        .filter(|source| is_production_path(&source.workspace_path))
        .map(|source| (source.workspace_path.as_str(), &source.syntax))
        .collect::<Vec<_>>();
    refused_among(&production)
}

/// Assert that every refused holder is on the baseline, and that every
/// baseline holder is still refused.
///
/// # Panics
///
/// Panics on a refused holder off the baseline, on a baseline entry no holder
/// is refused for, or when the workspace source tree cannot be read or parsed.
pub fn assert_traits_are_held_for_one_capability(workspace_root: &str, baseline: &[&str]) {
    let refused = refused_holders(workspace_root);
    let keys = refused.iter().map(RefusedHolder::key).collect::<BTreeSet<_>>();
    let baseline = baseline.iter().copied().collect::<BTreeSet<_>>();
    let unexpected = refused
        .iter()
        .filter(|holder| !baseline.contains(holder.key().as_str()))
        .map(RefusedHolder::report)
        .collect::<Vec<_>>();
    let stale = baseline.iter().copied().filter(|key| !keys.contains(*key)).collect::<Vec<_>>();
    assert!(
        unexpected.is_empty(),
        "{} holders call fewer than half of the methods of the trait they hold; give each the trait of the capability it uses, split off by caller (the baseline only shrinks):\n{}",
        unexpected.len(),
        unexpected.join("\n")
    );
    assert!(
        stale.is_empty(),
        "these baseline holders no longer call fewer than half of their trait; delete them from the baseline:\n{}",
        stale.join("\n")
    );
}

/// The refused holders among `sources`, each a workspace-relative path and its
/// syntax tree, sorted.
fn refused_among(sources: &[(&str, &File)]) -> Vec<RefusedHolder> {
    let traits = DeclaredTraits::collect(sources.iter().map(|(_, syntax)| *syntax));
    let mut refused = HolderSearch::over(sources, &traits)
        .measured(&traits)
        .filter(|(_, methods, called)| !called.is_empty() && called.len() * 2 < methods.len())
        .map(|(holder, methods, called)| RefusedHolder {
            path: holder.path.to_owned(),
            line: holder.line,
            holder: holder.name,
            trait_name: holder.trait_name,
            method_count: methods.len(),
            called: called.into_iter().collect(),
        })
        .collect::<Vec<_>>();
    refused.sort();
    refused
}

#[cfg(test)]
mod tests;
