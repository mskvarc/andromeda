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
    compacted::Compacted,
    compacted_mode::CompactedMode,
    compacted_object_builder::CompactedObjectBuilder,
    compacted_type::CompactedType,
    expanded_item::{ExpandedItem, date_time_value},
    member_insertion::add_value,
    node_target::NodeTarget,
    reserved_terms::IriTerm,
    selection::{KeyScope, SelectedTerm},
    term_context::TermContext,
    undecidable::Undecidable,
    value_rule::ValueRule,
};
use andromeda_jsonld::engine::compaction_context::ContextScope;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use std::sync::Arc;

/// One run of the walk over one document.
///
/// A geometry is written as the typed geometry it is wherever the compact model
/// reads the compacted object as that geometry, so no position is written only
/// to be read back.
///
/// Below a term carrying a scoped context the walk runs on in the context that
/// makes of the one it met the term in (JSON-LD 1.1 API section 6.1.2): a
/// property-scoped context for the value compacted under the term, a
/// type-scoped one for the members of a node of that type, which a node object
/// below them leaves again for the context the type's was applied over.
#[derive(Debug)]
pub(crate) struct Walk<'t> {
    /// The active context every key and value is decided in.
    pub(crate) terms: &'t TermContext,
    /// The context the types of the node being compacted are compacted in:
    /// the active context of the member the node is the value of.
    pub(crate) types: &'t TermContext,
    /// The context a type-scoped active context was applied over, which a
    /// node object below it is compacted in; `None` when no type-scoped
    /// context is in force.
    previous: Option<&'t TermContext>,
}

impl<'t> Walk<'t> {
    /// A walk deciding every term in `terms`.
    pub(crate) const fn new(terms: &'t TermContext) -> Walk<'t> {
        Walk {
            terms,
            types: terms,
            previous: None,
        }
    }

    /// The walk over the members of the node being compacted: its active
    /// context also the one the types of the nodes below are compacted in.
    pub(crate) const fn members(&self) -> Walk<'t> {
        Walk {
            terms: self.terms,
            types: self.terms,
            previous: self.previous,
        }
    }

    /// The walk over the members of a node of a type whose term carries a
    /// type-scoped context, which makes `scoped` of the active context.
    pub(crate) const fn type_scoped<'s>(&'s self, scoped: &'s TermContext) -> Walk<'s> {
        Walk {
            terms: scoped,
            types: scoped,
            previous: Some(self.terms),
        }
    }

    /// Whether a type-scoped context is in force, which a node object below
    /// it leaves.
    pub(crate) const fn holds_type_scope(&self) -> bool {
        self.previous.is_some()
    }

    /// Compact one item that is not a list written under its own key, in the
    /// context in force for it: the context a node object leaves a type-scoped
    /// context for, and the one the scoped context of `key` makes, when its
    /// term carries one (JSON-LD 1.1 API section 6.1.2, its first steps).
    pub(crate) fn compact_item<'a, M: CompactedMode>(&mut self, item: &ExpandedItem<'a, M>, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        let reverts = self.previous.filter(|_| opens_node(item));
        if reverts.is_none() && key.scope() == KeyScope::Unscoped {
            return self.compact_in_force(item, key);
        }
        if !follows_scope(item) {
            return Err(Undecidable::PropertyScopedContext);
        }
        let scoped = match (key.scope(), reverts) {
            (KeyScope::Unscoped, _) => None,
            (KeyScope::Scoped, Some(_)) => return Err(Undecidable::PropertyScopedContext),
            (KeyScope::Scoped, None) => self.terms.scoped(ContextScope::Property, key.key())?,
        };
        let active = scoped.as_deref().or(reverts).unwrap_or(self.terms);
        let key = active.reselected(key);
        let mut walk = Walk {
            terms: active,
            types: self.terms,
            previous: if reverts.is_some() { None } else { self.previous },
        };
        walk.compact_in_force(item, &key)
    }

    /// Compact one item in the context in force: a value object or node
    /// reference by value compaction (JSON-LD 1.1 API section 6.3), a node by
    /// node compaction, a list inside a list as a nested list object.
    fn compact_in_force<'a, M: CompactedMode>(&mut self, item: &ExpandedItem<'a, M>, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match item {
            ExpandedItem::Value(value) => self.terms.value(value, key),
            ExpandedItem::Json(literal) => self.terms.json_value(literal, key),
            ExpandedItem::DateTime(text) => match key.values() {
                ValueRule::DateTime => Ok(Compacted::String(Arc::clone(text))),
                ValueRule::Bare | ValueRule::BareUnlessString | ValueRule::Identifier | ValueRule::Json | ValueRule::Processor => {
                    self.terms.processor_value(&date_time_value(text), key.key())
                }
            },
            ExpandedItem::Reference(target) => self.terms.reference_value(target, key),
            ExpandedItem::StoredReference(uri, target) => {
                if key.values() == ValueRule::Identifier && self.terms.is_own_identifier_compaction(uri) {
                    return Ok(Compacted::Uri(uri));
                }
                self.terms.reference_value(target, key).map(|compacted| compacted.carrying(uri))
            }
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
    pub(crate) fn write_identity(
        &self,
        result: &mut CompactedObjectBuilder<'_>,
        id: Option<&IriTerm>,
        types: &[Option<CompactedType>],
    ) -> Result<(), Undecidable> {
        if let Some(id) = id {
            let compacted = self.terms.identifier(id)?;
            result.insert(Arc::clone(self.terms.keywords().id()), optional_string(compacted));
        }
        self.write_types(result, types);
        Ok(())
    }

    /// Write the `@id` and `@type` entries of a node whose `@id` is `id`, a
    /// URI the model holds typed, as [`Walk::write_identity`] does; the `@id`
    /// is held as `id` when it compacts to its own spelling.
    pub(crate) fn write_stored_identity<'a>(
        &self,
        result: &mut CompactedObjectBuilder<'a>,
        id: &'a Uri,
        types: &[Option<CompactedType>],
    ) -> Result<(), Undecidable> {
        let compacted = if self.terms.is_own_identifier_compaction(id) {
            Compacted::Uri(id)
        } else {
            optional_string(self.terms.identifier(NodeTarget::stored(id).term())?).carrying(id)
        };
        result.insert(Arc::clone(self.terms.keywords().id()), compacted);
        self.write_types(result, types);
        Ok(())
    }

    /// Write the `@type` entry of a node whose types compacted to `types`.
    fn write_types(&self, result: &mut CompactedObjectBuilder<'_>, types: &[Option<CompactedType>]) {
        let keywords = self.terms.keywords();
        let value = match types {
            [] => return,
            [single] => optional_type(single.as_ref()),
            several => Compacted::Array(several.iter().map(Option::as_ref).map(optional_type).collect()),
        };
        add_value(result, keywords.type_key(), value, keywords.types_form());
    }
}

/// A compacted type as the value it is written as, or `null` where IRI
/// compaction gives nothing.
fn optional_type<'a>(compacted: Option<&CompactedType>) -> Compacted<'a> {
    compacted.map_or(Compacted::Null, CompactedType::compacted)
}

/// A compacted IRI as a JSON string, or `null` where IRI compaction gives
/// nothing.
fn optional_string<'a>(text: Option<Arc<str>>) -> Compacted<'a> {
    text.map_or(Compacted::Null, Compacted::String)
}

/// Whether `item` is a node object holding more than an `@id`, which leaves a
/// type-scoped context in force above it.
const fn opens_node<M: CompactedMode>(item: &ExpandedItem<'_, M>) -> bool {
    match item {
        ExpandedItem::Node(..)
        | ExpandedItem::List(_)
        | ExpandedItem::StoredInstance(_)
        | ExpandedItem::WrittenInstance(_)
        | ExpandedItem::Geometry(_)
        | ExpandedItem::WrappedObject(_) => true,
        ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::DateTime(_) | ExpandedItem::Reference(_) | ExpandedItem::StoredReference(..) => false,
    }
}

/// Whether the walk compacts `item` in a context other than the one its key
/// was selected in; it leaves a list, a geometry and a wrapped object there to
/// the processor.
const fn follows_scope<M: CompactedMode>(item: &ExpandedItem<'_, M>) -> bool {
    match item {
        ExpandedItem::Value(_)
        | ExpandedItem::Json(_)
        | ExpandedItem::DateTime(_)
        | ExpandedItem::Reference(_)
        | ExpandedItem::StoredReference(..)
        | ExpandedItem::Node(..)
        | ExpandedItem::StoredInstance(_)
        | ExpandedItem::WrittenInstance(_) => true,
        ExpandedItem::List(_) | ExpandedItem::Geometry(_) | ExpandedItem::WrappedObject(_) => false,
    }
}
