//! The term walk: compacting the model one term at a time.
//!
//! The walk follows the JSON-LD 1.1 API compaction algorithm (section 6.1)
//! over the expanded document the model stands for, without that document
//! ever being built: each node is written straight into the compacted object,
//! each key and value decided by the processed context (see
//! [`TermContext`](crate::term_context::TermContext)). This module holds the
//! walk's state and its dispatch over the items of an expanded property; the
//! steps live with the nodes they compact.

use crate::{
    compacted::{Compacted, CompactedObject},
    compacted_mode::CompactedMode,
    expanded_item::ExpandedItem,
    member_insertion::add_value,
    reserved_terms::IriTerm,
    selection::SelectedTerm,
    term_context::TermContext,
    undecidable::Undecidable,
};
use std::sync::Arc;

/// One run of the walk over one document.
///
/// A geometry is written as the typed geometry it is wherever the compact model
/// reads the compacted object as that geometry, so no position is written only
/// to be read back.
#[derive(Debug)]
pub(crate) struct Walk<'t> {
    /// The processed context every decision is taken in.
    pub(crate) terms: &'t TermContext,
}

impl<'t> Walk<'t> {
    /// A walk deciding every term in `terms`.
    pub(crate) const fn new(terms: &'t TermContext) -> Walk<'t> {
        Walk { terms }
    }

    /// Compact one item that is not a list written under its own key: a
    /// value object or node reference by value compaction (JSON-LD 1.1 API
    /// section 6.3), a node by node compaction, a list inside a list as a
    /// nested list object.
    pub(crate) fn compact_item<'a, M: CompactedMode>(&mut self, item: &ExpandedItem<'a, M>, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match item {
            ExpandedItem::Value(value) => self.terms.value(value, key.key()),
            ExpandedItem::Reference(target) => self.terms.reference_value(target, key),
            ExpandedItem::Node(node, target) => self.compact_value_node(*node, target.as_ref()),
            ExpandedItem::List(items) => self.compact_nested_list(items, key),
            ExpandedItem::StoredInstance(stored) => self.compact_stored_instance(stored),
            ExpandedItem::WrittenInstance(written) => self.compact_written_instance(written),
            ExpandedItem::Geometry(value) => self.compact_geometry(value),
            ExpandedItem::WrappedObject(uri) => self.compact_wrapped_object(uri),
        }
    }

    /// Write a node's `@id` and `@type` entries (JSON-LD 1.1 API section 6.1,
    /// the `@id` and `@type` steps), `types` being what its types compacted
    /// to.
    ///
    /// The caller compacts the types first, so a compacted type that is a term
    /// carrying a type-scoped context is refused before anything is written,
    /// as the algorithm applies such a context before it compacts the node's
    /// members.
    pub(crate) fn write_identity(&self, result: &mut CompactedObject<'_>, id: Option<&IriTerm>, types: &[Option<Arc<str>>]) -> Result<(), Undecidable> {
        let keywords = self.terms.keywords();
        if let Some(id) = id {
            let compacted = self.terms.identifier(id)?;
            result.insert(Arc::clone(keywords.id()), optional_string(compacted));
        }
        let value = match types {
            [] => return Ok(()),
            [single] => optional_string(single.clone()),
            several => Compacted::Array(several.iter().cloned().map(optional_string).collect()),
        };
        add_value(result, keywords.type_key(), value, keywords.types_form());
        Ok(())
    }
}

/// A compacted IRI as a JSON string, or `null` where IRI compaction gives
/// nothing.
fn optional_string<'a>(text: Option<Arc<str>>) -> Compacted<'a> {
    text.map_or(Compacted::Null, Compacted::String)
}
