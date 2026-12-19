//! Whether the declared type of a field or parameter holds a measured trait.
//!
//! A type holds a trait when it is the trait as an object (`dyn T`), as
//! `impl T`, or a type parameter bounded by it, alone or behind a reference,
//! `Arc`, `Box` or `Rc`. A trait reached only through another container, such
//! as an `Option` or a `Vec`, is not called through the holder itself, so the
//! type does not hold it.

use crate::trait_capability::declared_traits::DeclaredTraits;
use std::collections::{BTreeMap, BTreeSet};
use syn::{GenericArgument, Generics, Path, PathArguments, Token, Type, TypeParamBound, WherePredicate, punctuated::Punctuated};

/// The pointers a holder may keep its trait behind.
const POINTERS: [&str; 3] = ["Arc", "Box", "Rc"];

/// The traits each type parameter in scope is bounded by.
#[derive(Debug, Default)]
pub(crate) struct TypeBounds {
    /// The names of the traits bounding each type parameter, by its name.
    bounds: BTreeMap<String, BTreeSet<String>>,
}

impl TypeBounds {
    /// These bounds with those `generics` declares, in its parameter list and
    /// its `where` clause, added.
    pub(crate) fn with(&self, generics: &Generics) -> TypeBounds {
        let mut bounds = self.bounds.clone();
        for parameter in generics.type_params() {
            bounds.entry(parameter.ident.to_string()).or_default().extend(trait_names(&parameter.bounds));
        }
        for predicate in generics.where_clause.iter().flat_map(|clause| &clause.predicates) {
            if let WherePredicate::Type(predicate) = predicate
                && let Type::Path(bounded) = &predicate.bounded_ty
                && bounded.qself.is_none()
                && let Some(parameter) = bounded.path.get_ident()
            {
                bounds.entry(parameter.to_string()).or_default().extend(trait_names(&predicate.bounds));
            }
        }
        TypeBounds { bounds }
    }

    /// The names of the measured traits `ty` holds.
    pub(crate) fn held_traits(&self, ty: &Type, traits: &DeclaredTraits) -> BTreeSet<String> {
        if let Type::Reference(reference) = ty {
            self.held_traits(&reference.elem, traits)
        } else if let Type::Paren(parenthesized) = ty {
            self.held_traits(&parenthesized.elem, traits)
        } else if let Type::Group(grouped) = ty {
            self.held_traits(&grouped.elem, traits)
        } else if let Type::TraitObject(object) = ty {
            measured_bounds(&object.bounds, traits)
        } else if let Type::ImplTrait(implemented) = ty {
            measured_bounds(&implemented.bounds, traits)
        } else if let Type::Path(path) = ty
            && path.qself.is_none()
        {
            self.held_through_path(&path.path, traits)
        } else {
            BTreeSet::new()
        }
    }

    /// The measured traits a path type holds: a bounded type parameter, or a
    /// pointer to a type that holds one.
    fn held_through_path(&self, path: &Path, traits: &DeclaredTraits) -> BTreeSet<String> {
        if let Some(parameter) = path.get_ident() {
            return self
                .bounds
                .get(&parameter.to_string())
                .into_iter()
                .flatten()
                .filter(|name| traits.methods(name).is_some())
                .cloned()
                .collect();
        }
        let Some(pointer) = path.segments.last().filter(|segment| POINTERS.iter().any(|name| segment.ident == name)) else {
            return BTreeSet::new();
        };
        let PathArguments::AngleBracketed(arguments) = &pointer.arguments else {
            return BTreeSet::new();
        };
        match arguments.args.iter().collect::<Vec<_>>().as_slice() {
            [GenericArgument::Type(inner)] => self.held_traits(inner, traits),
            _other => BTreeSet::new(),
        }
    }
}

/// The names of every trait among `bounds`.
fn trait_names(bounds: &Punctuated<TypeParamBound, Token![+]>) -> impl Iterator<Item = String> + '_ {
    bounds.iter().filter_map(|bound| {
        if let TypeParamBound::Trait(trait_bound) = bound {
            trait_bound.path.segments.last().map(|segment| segment.ident.to_string())
        } else {
            None
        }
    })
}

/// The names of the measured traits among `bounds`.
fn measured_bounds(bounds: &Punctuated<TypeParamBound, Token![+]>, traits: &DeclaredTraits) -> BTreeSet<String> {
    trait_names(bounds).filter(|name| traits.methods(name).is_some()).collect()
}
