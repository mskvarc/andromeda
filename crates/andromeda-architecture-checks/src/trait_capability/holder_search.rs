//! Every holder of a measured trait in the production sources, and the `impl`
//! blocks a field holder's calls are read from.
//!
//! A field is read across every `impl` block of its struct in its package,
//! since an inherent block and the trait implementations of one struct all
//! reach the same field. Structs are told apart by package and name.

use crate::{
    source_scan::PACKAGE_DIRECTORIES,
    test_only::{impl_item_is_test_only, is_test_only, item_is_test_only, trait_item_is_test_only},
    trait_capability::{
        declared_traits::DeclaredTraits,
        held_calls::{Access, called_methods},
        holding_type::TypeBounds,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    Block,
    File,
    FnArg,
    Generics,
    Ident,
    ImplItem,
    ImplItemFn,
    Item,
    ItemFn,
    ItemImpl,
    ItemStruct,
    ItemTrait,
    Member,
    Pat,
    Signature,
    TraitItem,
    TraitItemFn,
    Type,
    spanned::Spanned,
    visit::{Visit, visit_impl_item, visit_impl_item_fn, visit_item, visit_item_fn, visit_item_impl, visit_item_trait, visit_trait_item, visit_trait_item_fn},
};

/// One field or parameter that holds a measured trait.
pub(crate) struct Holder<'a> {
    /// Workspace-relative path of the file that declares the holder.
    pub(crate) path: &'a str,
    /// One-based line the holder is declared on.
    pub(crate) line: usize,
    /// `Struct.field`, or the function and its parameter, after the type or
    /// trait whose block declares the function, as in `Type::function(parameter)`.
    pub(crate) name: String,
    /// The name of the trait held.
    pub(crate) trait_name: String,
    /// Where the holder's calls are read.
    reach: Reach<'a>,
}

/// Where the calls on a holder are read.
enum Reach<'a> {
    /// A field, read in every `impl` block of its struct in its package.
    Field {
        /// The package of the struct.
        package: &'a str,
        /// The struct.
        structure: &'a Ident,
        /// The field.
        member: Member,
    },
    /// A parameter, read in its function's body.
    Parameter {
        /// The parameter's name.
        parameter: &'a Ident,
        /// The function's body.
        body: &'a Block,
    },
}

/// The holders of the measured traits, and the `impl` blocks of every type.
#[derive(Default)]
pub(crate) struct HolderSearch<'a> {
    /// Every holder found.
    holders: Vec<Holder<'a>>,
    /// The `impl` blocks of each type, by its package and then its name.
    impls: BTreeMap<&'a str, BTreeMap<String, Vec<&'a ItemImpl>>>,
}

impl<'a> HolderSearch<'a> {
    /// Search `sources`, each a workspace-relative path and its syntax tree.
    pub(crate) fn over(sources: &[(&'a str, &'a File)], traits: &DeclaredTraits) -> HolderSearch<'a> {
        let mut found = HolderSearch::default();
        for (path, syntax) in sources {
            let mut search = SourceSearch {
                path,
                package: package_of(path),
                traits,
                scopes: Vec::new(),
                found: &mut found,
            };
            search.visit_file(syntax);
        }
        found
    }

    /// Every holder found, with the methods of the trait it holds and those of
    /// them called on it.
    pub(crate) fn measured<'t>(self, traits: &'t DeclaredTraits) -> impl Iterator<Item = (Holder<'a>, &'t BTreeSet<String>, BTreeSet<String>)> {
        let HolderSearch { holders, impls } = self;
        holders.into_iter().filter_map(move |holder| {
            let methods = traits.methods(&holder.trait_name)?;
            let called = called_on(&impls, &holder, methods);
            Some((holder, methods, called))
        })
    }
}

/// The methods among `methods` called on `holder`, a field's read in `impls`.
fn called_on(impls: &BTreeMap<&str, BTreeMap<String, Vec<&ItemImpl>>>, holder: &Holder<'_>, methods: &BTreeSet<String>) -> BTreeSet<String> {
    match &holder.reach {
        Reach::Field { package, structure, member } => impls
            .get(package)
            .and_then(|types| types.get(&structure.to_string()))
            .into_iter()
            .flatten()
            .flat_map(|block| &block.items)
            .filter(|item| !impl_item_is_test_only(item))
            .filter_map(|item| if let ImplItem::Fn(function) = item { Some(&function.block) } else { None })
            .flat_map(|body| called_methods(body, Access::Field(member), methods))
            .collect(),
        Reach::Parameter { parameter, body } => called_methods(body, Access::Parameter(parameter), methods),
    }
}

/// Searches one source.
struct SourceSearch<'a, 's> {
    /// Workspace-relative path of the source.
    path: &'a str,
    /// The package the source belongs to.
    package: &'a str,
    /// The measured traits.
    traits: &'s DeclaredTraits,
    /// The enclosing `impl` or trait blocks, innermost last: the bounds their
    /// generics declare, and the type or trait the block belongs to.
    scopes: Vec<(TypeBounds, Option<&'a Ident>)>,
    /// What the search has found so far.
    found: &'s mut HolderSearch<'a>,
}

impl<'a> SourceSearch<'a, '_> {
    /// The bounds of the innermost enclosing block with those `generics`
    /// declares added.
    fn bounds_with(&self, generics: &Generics) -> TypeBounds {
        match self.scopes.last() {
            Some((bounds, _)) => bounds.with(generics),
            None => TypeBounds::default().with(generics),
        }
    }

    /// The type or trait of the innermost enclosing block.
    fn owner(&self) -> Option<&'a Ident> {
        self.scopes.last().and_then(|(_, owner)| *owner)
    }

    /// Enter a block declaring `generics` for `owner`, search it with
    /// `search`, and leave it.
    fn within(&mut self, generics: &Generics, owner: Option<&'a Ident>, search: impl FnOnce(&mut Self)) {
        let bounds = self.bounds_with(generics);
        self.scopes.push((bounds, owner));
        search(self);
        self.scopes.pop();
    }

    /// Record every parameter of `signature` that holds a measured trait.
    fn record_parameters(&mut self, owner: Option<&Ident>, signature: &'a Signature, body: &'a Block, bounds: &TypeBounds) {
        let function = owner.map_or_else(|| signature.ident.to_string(), |owner| format!("{owner}::{}", signature.ident));
        for input in &signature.inputs {
            let FnArg::Typed(typed) = input else {
                continue;
            };
            let Pat::Ident(binding) = typed.pat.as_ref() else {
                continue;
            };
            for trait_name in bounds.held_traits(&typed.ty, self.traits) {
                self.found.holders.push(Holder {
                    path: self.path,
                    line: binding.ident.span().start().line,
                    name: format!("{function}({})", binding.ident),
                    trait_name,
                    reach: Reach::Parameter {
                        parameter: &binding.ident,
                        body,
                    },
                });
            }
        }
    }
}

impl<'a> Visit<'a> for SourceSearch<'a, '_> {
    fn visit_item(&mut self, item: &'a Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'a ImplItem) {
        if impl_item_is_test_only(item) {
            return;
        }
        visit_impl_item(self, item);
    }

    fn visit_trait_item(&mut self, item: &'a TraitItem) {
        if trait_item_is_test_only(item) {
            return;
        }
        visit_trait_item(self, item);
    }

    fn visit_item_struct(&mut self, item: &'a ItemStruct) {
        let bounds = TypeBounds::default().with(&item.generics);
        for (field, member) in item.fields.iter().zip(item.fields.members()) {
            if is_test_only(&field.attrs) {
                continue;
            }
            let line = field
                .ident
                .as_ref()
                .map_or_else(|| field.ty.span().start().line, |ident| ident.span().start().line);
            let field_name = match &member {
                Member::Named(ident) => ident.to_string(),
                Member::Unnamed(index) => index.index.to_string(),
            };
            for trait_name in bounds.held_traits(&field.ty, self.traits) {
                self.found.holders.push(Holder {
                    path: self.path,
                    line,
                    name: format!("{}.{field_name}", item.ident),
                    trait_name,
                    reach: Reach::Field {
                        package: self.package,
                        structure: &item.ident,
                        member: member.clone(),
                    },
                });
            }
        }
    }

    fn visit_item_impl(&mut self, item: &'a ItemImpl) {
        let owner = type_name(&item.self_ty);
        if let Some(owner) = owner {
            self.found
                .impls
                .entry(self.package)
                .or_default()
                .entry(owner.to_string())
                .or_default()
                .push(item);
        }
        self.within(&item.generics, owner, |search| visit_item_impl(search, item));
    }

    fn visit_item_trait(&mut self, item: &'a ItemTrait) {
        self.within(&item.generics, Some(&item.ident), |search| visit_item_trait(search, item));
    }

    fn visit_item_fn(&mut self, item: &'a ItemFn) {
        let bounds = TypeBounds::default().with(&item.sig.generics);
        self.record_parameters(None, &item.sig, &item.block, &bounds);
        visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'a ImplItemFn) {
        let bounds = self.bounds_with(&item.sig.generics);
        self.record_parameters(self.owner(), &item.sig, &item.block, &bounds);
        visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'a TraitItemFn) {
        if let Some(body) = &item.default {
            let bounds = self.bounds_with(&item.sig.generics);
            self.record_parameters(self.owner(), &item.sig, body, &bounds);
        }
        visit_trait_item_fn(self, item);
    }
}

/// The type an `impl` block is for, if it names one.
fn type_name(ty: &Type) -> Option<&Ident> {
    if let Type::Reference(reference) = ty {
        return type_name(&reference.elem);
    }
    let Type::Path(path) = ty else {
        return None;
    };
    path.path.segments.last().map(|segment| &segment.ident)
}

/// The package a workspace-relative path belongs to: the package directory and
/// the package's name, or the empty name of the root package.
fn package_of(workspace_path: &str) -> &str {
    let mut segments = workspace_path.splitn(3, '/');
    if let (Some(directory), Some(package), Some(_)) = (segments.next(), segments.next(), segments.next())
        && PACKAGE_DIRECTORIES.contains(&directory)
    {
        return &workspace_path[..directory.len() + 1 + package.len()];
    }
    ""
}
