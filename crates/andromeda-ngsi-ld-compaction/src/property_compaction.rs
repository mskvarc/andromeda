//! Compacting the items of one expanded property into the object that holds
//! them (JSON-LD 1.1 API section 6.1, the expanded-property step).
//!
//! Each item selects its own key (a language-tagged string and a node
//! reference of one property can land under different terms), and is added
//! under it by the selected term's container: a `@list` term takes a list's
//! items as its array, a `@language` term keys strings by their language, and
//! every other term takes the compacted item through the add-value rule, the
//! JSON of a `@json` literal through the rule that keeps it one value.

use crate::{
    array_form::ArrayForm,
    compacted::{Compacted, CompactedObject},
    compacted_key::CompactedKey,
    compacted_mode::CompactedMode,
    compacted_object_builder::CompactedObjectBuilder,
    expanded_item::{ExpandedItem, scalar_of},
    literal_compaction::literal_tree,
    member_insertion::{add_json_literal, add_value},
    selected_for::Property,
    selection::{SelectedTerm, Selection},
    undecidable::Undecidable,
    value_shape::ValueShape,
    walk::Walk,
};
use jsonld::{BlankIdBuf, ContainerKind, IriBuf, Value, compaction::ValueKind, syntax::Keyword};
use std::sync::Arc;

impl Walk<'_> {
    /// Compact every item of `property` into `result`.
    ///
    /// A property holding no item still gets its key, with an empty array.
    pub(crate) fn compact_property<'a, M: CompactedMode>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        property: Property<'_>,
        items: &[ExpandedItem<'a, M>],
    ) -> Result<(), Undecidable> {
        if items.is_empty() {
            if let Some(selected) = self.terms.select(property, ValueShape::EmptyArray)? {
                add_value(result, selected.key(), Compacted::Array(Vec::new()), ArrayForm::Kept);
            }
            return Ok(());
        }
        for item in items {
            if let Some(selected) = self.select_for(property, item)? {
                self.place(result, &selected, item)?;
            }
        }
        Ok(())
    }

    /// Compact the instance nodes of one attribute, as `instances` hands them
    /// over, into `result` under the key every instance node of the attribute
    /// selects.
    pub(crate) fn compact_attribute<'a, M: CompactedMode + 'a>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        key: &SelectedTerm,
        instances: impl IntoIterator<Item = ExpandedItem<'a, M>>,
    ) -> Result<(), Undecidable> {
        let mut instances = instances.into_iter().peekable();
        if instances.peek().is_none() {
            add_value(result, key.key(), Compacted::Array(Vec::new()), ArrayForm::Kept);
        }
        instances.try_for_each(|instance| self.place(result, key, &instance))
    }

    /// The key `property` is written under for `item`.
    fn select_for<M: CompactedMode>(&self, property: Property<'_>, item: &ExpandedItem<'_, M>) -> Selection {
        match item {
            ExpandedItem::List(list) => {
                let kinds: Vec<ValueKind<'_, IriBuf, BlankIdBuf>> = list.iter().map(ExpandedItem::kind).collect();
                self.terms.select(property, ValueShape::List(&kinds))
            }
            ExpandedItem::Value(value) => self.terms.select(property, ValueShape::Value(value)),
            ExpandedItem::Json(_) => self.terms.select(property, ValueShape::Json),
            ExpandedItem::DateTime(_) => self.terms.select(property, ValueShape::DateTime),
            ExpandedItem::Reference(target) | ExpandedItem::StoredReference(_, target) => self.terms.select(property, ValueShape::Node(Some(target))),
            ExpandedItem::Node(_, target) => self.terms.select(property, ValueShape::Node(target.as_ref())),
            ExpandedItem::StoredInstance(_) | ExpandedItem::WrittenInstance(_) | ExpandedItem::Geometry(_) | ExpandedItem::WrappedObject(_) => {
                self.terms.select(property, ValueShape::Node(None))
            }
        }
    }

    /// Add one compacted item under `key`, as the key's container says.
    fn place<'a, M: CompactedMode>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        key: &SelectedTerm,
        item: &ExpandedItem<'a, M>,
    ) -> Result<(), Undecidable> {
        let form = key.form();
        if let ExpandedItem::List(items) = item {
            return self.place_list(result, key, items, form);
        }
        if !key.container().contains(ContainerKind::Language) {
            let compacted = self.compact_item(item, key)?;
            if is_json_literal(item) {
                add_json_literal(result, key.key(), compacted, form);
            } else {
                add_value(result, key.key(), compacted, form);
            }
            return Ok(());
        }
        // Under a `@language` container a value object is written as its bare
        // string under its language, and anything else under `@none`. The
        // value object is still compacted where its compaction can be refused
        // (a datatype IRI confused with a prefix), so the walk refuses it where
        // the processor does.
        let (compacted, language) = match item {
            ExpandedItem::Value(value) => {
                if !compacts_without_refusal(value) {
                    self.compact_item(item, key)?;
                }
                (scalar_of(value), value.language().map(|language| Arc::from(language.as_str())))
            }
            ExpandedItem::Json(literal) => (literal_tree(literal)?, None),
            ExpandedItem::DateTime(text) => {
                self.compact_item(item, key)?;
                (Compacted::String(Arc::clone(text)), None)
            }
            ExpandedItem::Reference(_)
            | ExpandedItem::StoredReference(..)
            | ExpandedItem::Node(..)
            | ExpandedItem::List(_)
            | ExpandedItem::StoredInstance(_)
            | ExpandedItem::WrittenInstance(_)
            | ExpandedItem::Geometry(_)
            | ExpandedItem::WrappedObject(_) => (self.compact_item(item, key)?, None),
        };
        let map_key = CompactedKey::from(language.unwrap_or_else(|| Arc::clone(self.terms.keywords().none())));
        let map = result.language_map(key.key())?;
        if is_json_literal(item) {
            add_json_literal(map, &map_key, compacted, form);
        } else {
            add_value(map, &map_key, compacted, form);
        }
        Ok(())
    }

    /// Add a list object under `key`: as the key's array under a `@list`
    /// term, as a `{"@list": [..]}` object otherwise.
    fn place_list<'a, M: CompactedMode>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        key: &SelectedTerm,
        items: &[ExpandedItem<'a, M>],
        form: ArrayForm,
    ) -> Result<(), Undecidable> {
        let compacted = match self.compact_collection(items, key)? {
            array @ Compacted::Array(_) => array,
            single @ (Compacted::Null
            | Compacted::Boolean(_)
            | Compacted::Number(_)
            | Compacted::String(_)
            | Compacted::Object(_)
            | Compacted::Geometry(_)
            | Compacted::Uri(_)
            | Compacted::TypeName(_)) => Compacted::Array(vec![single]),
        };
        if key.container().contains(ContainerKind::List) {
            result.insert(key.key().clone(), compacted);
        } else {
            let list = CompactedObject::of_distinct(vec![(CompactedKey::from(Arc::clone(self.terms.keywords().list())), compacted)]);
            add_value(result, key.key(), Compacted::Object(list), form);
        }
        Ok(())
    }

    /// Compact the items of a list under `key`, dropping an item that
    /// compacts to `null`, and write a single remaining item bare unless the
    /// key keeps an array.
    pub(crate) fn compact_collection<'a, M: CompactedMode>(&mut self, items: &[ExpandedItem<'a, M>], key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        let mut compacted = Vec::with_capacity(items.len());
        for item in items {
            let item = self.compact_item(item, key)?;
            if !item.is_null() {
                compacted.push(item);
            }
        }
        let container = key.container();
        let keeps_array = container.contains(ContainerKind::List)
            || container.contains(ContainerKind::Set)
            || &**key.key() == Keyword::Graph.into_str()
            || &**key.key() == Keyword::Set.into_str();
        if compacted.len() != 1 || !self.terms.compacts_arrays() || keeps_array {
            return Ok(Compacted::Array(compacted));
        }
        Ok(compacted.into_iter().next().unwrap_or(Compacted::Null))
    }

    /// Compact a list held inside another list: the inner list's items as an
    /// array under a `@list` key, a list object otherwise.
    pub(crate) fn compact_nested_list<'a, M: CompactedMode>(
        &mut self,
        items: &[ExpandedItem<'a, M>],
        key: &SelectedTerm,
    ) -> Result<Compacted<'a>, Undecidable> {
        if key.container().contains(ContainerKind::List) {
            return self.compact_collection(items, key);
        }
        let mut result = CompactedObjectBuilder::new();
        self.compact_property(&mut result, Property::Keyword(Keyword::List), items)?;
        Ok(Compacted::Object(result.finish()))
    }
}

/// Whether `item` is a `@json` literal, whose compacted JSON is added as one
/// value.
const fn is_json_literal<M: CompactedMode>(item: &ExpandedItem<'_, M>) -> bool {
    matches!(item, ExpandedItem::Json(_) | ExpandedItem::Value(Value::Json(_)))
}

/// Whether value compaction cannot refuse `value`: it compacts no IRI, which
/// only a datatype makes it do.
const fn compacts_without_refusal(value: &Value<IriBuf>) -> bool {
    matches!(value, Value::Literal(_, None) | Value::LangString(_) | Value::Json(_))
}
