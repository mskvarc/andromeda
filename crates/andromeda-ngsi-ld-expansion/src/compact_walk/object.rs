//! Expanding one JSON object: a value object, a list or set object, or a node
//! object (JSON-LD 1.1 expansion algorithm, steps 9 to 20).

use crate::{
    compact_walk::{
        element::{Expanded, expand_element, expand_shaped},
        member::expand_member,
        value_object::expand_value_object,
    },
    decline::Decline,
    expanded_tree::{ExpandedItem, ExpandedNode},
    term_scope::{ExpandedTerm, TermScope, id_text, identifier_text},
};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeMembers, NodeShape};
use iri_rs::IriBuf;
use jsonld::{Id, Term, syntax::Keyword};
use rdfx::BlankIdBuf;
use std::{borrow::Cow, slice::from_ref};

/// One member of an object with its key expanded.
pub(crate) struct KeyedEntry<'k, 'n, N> {
    /// The key as written.
    pub key: Cow<'k, str>,
    /// What the key expanded to.
    pub term: ExpandedTerm,
    /// The value as written.
    pub value: N,
    /// The names of the value of a key that expands to `@type`, read once
    /// when the entry is made; `None` for every other key.
    types: Option<TypeNames<'n>>,
}

impl<'k, 'n, N: CompactNode<'n>> KeyedEntry<'k, 'n, N> {
    /// The entry of `value` under the key `key`, which expands to `term`.
    ///
    /// # Errors
    ///
    /// Declines a key expanding to `@type` whose value names a term with a
    /// scoped context, which the walk does not model.
    pub(crate) fn new(scope: &TermScope<'_>, key: Cow<'k, str>, term: ExpandedTerm, value: N) -> Result<KeyedEntry<'k, 'n, N>, Decline> {
        let types = match term.as_ref() {
            Term::Keyword(Keyword::Type) => {
                let names = TypeNames::of(value);
                if names.declare_scoped_context(scope) {
                    return Err(Decline::TypeScopedContext);
                }
                Some(names)
            }
            Term::Null | Term::Id(_) | Term::Keyword(_) => None,
        };
        Ok(KeyedEntry { key, term, value, types })
    }

    /// The one name the value of a key that expands to `@type` is, when it
    /// is a single string.
    pub(crate) fn single_type_name(&self) -> Option<&str> {
        match &self.types {
            Some(TypeNames::One(Some(name))) => Some(name),
            Some(TypeNames::One(None) | TypeNames::Many(_)) | None => None,
        }
    }
}

/// Expand an object written as the value of `active_property`, in the scope
/// already switched to the property-scoped context of `active_property`.
///
/// # Errors
///
/// Declines whatever the walk does not model.
pub(crate) fn expand_object<'n, N: CompactNode<'n>>(
    scope: &TermScope<'_>,
    active_property: Option<&str>,
    members: NodeMembers<'n, N>,
) -> Result<Expanded, Decline> {
    let mut entries = Vec::with_capacity(members.len());
    for (key, value) in members {
        let term = scope.expand_key(&key)?;
        match term.as_ref() {
            Term::Keyword(Keyword::Context) => return Err(Decline::EmbeddedContext),
            Term::Null | Term::Id(_) | Term::Keyword(_) => {}
        }
        entries.push(KeyedEntry::new(scope, key.into_text(), term, value)?);
    }
    let keyword = |wanted: Keyword| {
        entries
            .iter()
            .find(|entry| matches!(entry.term.as_ref(), Term::Keyword(found) if *found == wanted))
    };
    if keyword(Keyword::Value).is_some() {
        return expand_value_object(scope, &entries);
    }
    if let (Some(list), Some(_)) = (keyword(Keyword::List), active_property) {
        if entries.len() != 1 {
            return Err(Decline::UnsupportedKeyword);
        }
        let mut items = Vec::new();
        each_item(list.value, |item| {
            items.extend(expand_shaped(scope, active_property, item)?.into_items());
            Ok(())
        })?;
        scope.count_value()?;
        return Ok(Expanded::One(ExpandedItem::List(items)));
    }
    if let Some(set) = keyword(Keyword::Set) {
        if entries.len() != 1 {
            return Err(Decline::UnsupportedKeyword);
        }
        return expand_element(scope, active_property, set.value);
    }
    let mut node = NodeBuilder::default();
    for entry in &entries {
        node.add_json(scope, entry)?;
    }
    let finished = node.finish(active_property);
    if let Expanded::One(_) = finished {
        scope.count_value()?;
    }
    Ok(finished)
}

/// The names a `@type` value holds, in order, each read once: `None` for an
/// item that is no string.
enum TypeNames<'n> {
    /// The names of a value that is no array: the value itself.
    One(Option<Cow<'n, str>>),
    /// The names of the elements of an array.
    Many(Vec<Option<Cow<'n, str>>>),
}

impl<'n> TypeNames<'n> {
    /// The names the `@type` value `value` holds.
    fn of<N: CompactNode<'n>>(value: N) -> TypeNames<'n> {
        match value.shape() {
            NodeShape::Array(items) => TypeNames::Many(items.into_iter().map(CompactNode::text).collect()),
            NodeShape::String(name) => TypeNames::One(Some(name)),
            NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => TypeNames::One(None),
        }
    }

    /// The names, in order.
    fn names(&self) -> &[Option<Cow<'n, str>>] {
        match self {
            TypeNames::One(name) => from_ref(name),
            TypeNames::Many(names) => names,
        }
    }

    /// Whether one of the names is a term with a scoped context.
    fn declare_scoped_context(&self, scope: &TermScope<'_>) -> bool {
        self.names().iter().flatten().any(|name| scope.has_scoped_context(name))
    }
}

/// Hand `each` the shape of every item of `value` read as an array (`[value]`
/// for a non-array), each item read once.
///
/// # Errors
///
/// Returns the first refusal of `each`.
pub(crate) fn each_item<'n, N: CompactNode<'n>>(
    value: N,
    mut each: impl FnMut(NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> Result<(), Decline>,
) -> Result<(), Decline> {
    match value.shape() {
        NodeShape::Array(items) => items.into_iter().try_for_each(|item| each(item.shape())),
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            each(shape)
        }
    }
}

/// A node object being expanded, entry by entry (step 13).
#[derive(Default)]
pub(crate) struct NodeBuilder {
    /// The node so far.
    node: ExpandedNode,
    /// Whether an entry expanded to `@id` already.
    has_id: bool,
}

impl NodeBuilder {
    /// Add one entry written as JSON.
    ///
    /// # Errors
    ///
    /// Declines a keyword the walk does not model and a value the algorithm
    /// refuses.
    pub(crate) fn add_json<'n, N: CompactNode<'n>>(&mut self, scope: &TermScope<'_>, entry: &KeyedEntry<'_, 'n, N>) -> Result<(), Decline> {
        match entry.term.as_ref() {
            Term::Null => Ok(()),
            Term::Keyword(Keyword::Id) => {
                if self.has_id {
                    return Err(Decline::MalformedJsonLd);
                }
                let id = entry.value.text().ok_or(Decline::MalformedJsonLd)?;
                self.node.id = identifier_text(scope.expand_id(&id)?.as_ref());
                self.has_id = true;
                Ok(())
            }
            Term::Keyword(Keyword::Type) => entry.types.as_ref().map_or(Err(Decline::MalformedJsonLd), |types| self.add_types(scope, types)),
            Term::Keyword(_) => Err(Decline::UnsupportedKeyword),
            Term::Id(property) => {
                if let Some(name) = property_name(property)
                    && let Some(values) = expand_member(scope, &entry.key, entry.value)?
                {
                    self.node.add_member(name, values);
                }
                Ok(())
            }
        }
    }

    /// Add the types `types` names, the value of a key that expands to
    /// `@type`.
    ///
    /// # Errors
    ///
    /// Declines a name that is no string or expands to no IRI.
    fn add_types(&mut self, scope: &TermScope<'_>, types: &TypeNames<'_>) -> Result<(), Decline> {
        for type_name in types.names() {
            let type_name = type_name.as_deref().ok_or(Decline::MalformedJsonLd)?;
            match scope.expand_vocab(type_name)?.as_ref() {
                expanded @ Term::Id(_) => self.node.types.extend(identifier_text(expanded)),
                Term::Null | Term::Keyword(_) => return Err(Decline::MalformedJsonLd),
            }
        }
        Ok(())
    }

    /// Add a member whose values were expanded already.
    pub(crate) fn add_expanded(&mut self, name: String, values: Vec<ExpandedItem>) {
        self.node.add_member(name, values);
    }

    /// The node, or nothing for a node JSON-LD drops: a free-floating one
    /// (written at the top of the document) holding nothing but an `@id`
    /// (step 20).
    #[must_use]
    pub(crate) fn finish(mut self, active_property: Option<&str>) -> Expanded {
        let ExpandedNode { types, members, .. } = &self.node;
        if active_property.is_none() && types.is_empty() && members.is_empty() {
            return Expanded::Null;
        }
        self.node.merge_repeated_names();
        Expanded::One(ExpandedItem::Node(self.node))
    }
}

/// The member name a key that expanded to `property` names, or `None` for a
/// key expansion drops: one that expanded to text with no `:` (step 13.3).
pub(crate) fn property_name(property: &Id<IriBuf, BlankIdBuf>) -> Option<String> {
    let text = id_text(property);
    text.contains(':').then_some(text)
}
