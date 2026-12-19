//! The production traits whose holders are measured, each with the methods it
//! declares.
//!
//! A method is a function of the trait that takes `self`. An associated
//! function without a receiver cannot be called on a holder, so it is not
//! counted.

use crate::{
    test_only::{item_is_test_only, trait_item_is_test_only},
    trait_capability::MEASURED_METHOD_COUNT,
};
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    File,
    Item,
    ItemTrait,
    TraitItem,
    visit::{Visit, visit_item},
};

/// The measured traits of the workspace, by name.
#[derive(Debug, Default)]
pub(crate) struct DeclaredTraits {
    /// The methods of each trait that declares at least
    /// [`MEASURED_METHOD_COUNT`] of them.
    methods: BTreeMap<String, BTreeSet<String>>,
}

impl DeclaredTraits {
    /// The measured traits the production sources declare.
    pub(crate) fn collect<'a>(sources: impl IntoIterator<Item = &'a File>) -> DeclaredTraits {
        let mut declared = DeclaredTraits::default();
        for syntax in sources {
            declared.visit_file(syntax);
        }
        declared
    }

    /// The methods of the measured trait named `name`, if one is.
    pub(crate) fn methods(&self, name: &str) -> Option<&BTreeSet<String>> {
        self.methods.get(name)
    }
}

impl<'a> Visit<'a> for DeclaredTraits {
    fn visit_item(&mut self, item: &'a Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_item_trait(&mut self, item: &'a ItemTrait) {
        let methods = item
            .items
            .iter()
            .filter(|member| !trait_item_is_test_only(member))
            .filter_map(|member| {
                if let TraitItem::Fn(function) = member
                    && function.sig.receiver().is_some()
                {
                    Some(function.sig.ident.to_string())
                } else {
                    None
                }
            })
            .collect::<BTreeSet<_>>();
        if methods.len() >= MEASURED_METHOD_COUNT {
            self.methods.insert(item.ident.to_string(), methods);
        }
    }
}
