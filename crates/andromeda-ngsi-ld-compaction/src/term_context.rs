//! The processed request context, asked one term at a time.
//!
//! Compaction (JSON-LD 1.1 API section 6) decides every key and value of a
//! compacted document against the active context: IRI compaction with term
//! selection (sections 6.2 and 6.2.2) for keys and `@type` values, value
//! compaction (section 6.3) for value objects and node references.
//! [`TermContext`] asks the library those questions directly, without building
//! a document for them, and refuses a selected term whose definition makes
//! compaction depend on more than the term itself (see
//! [`Undecidable`](crate::undecidable::Undecidable)).
//!
//! A selected key depends only on the property, the shape of the value (see
//! [`Shape`]) and the context, and an `@type` value only on the type and the
//! context, while every entity of a page asks the same questions again. Each
//! answer is therefore asked of the library once per request and remembered:
//! the members and types NGSI-LD reserves in fixed cells, the names the model
//! holds as text by their text. A value whose shape no remembered answer may
//! stand for is asked about directly.

#![expect(clippy::absolute_paths, reason = "clippy reads a nested item of a grouped import as an inline path")]

mod scoped_contexts;

use crate::{
    array_form::ArrayForm,
    compacted::{Compacted, ProcessorCompacted},
    compacted_key::CompactedKey,
    compacted_type::CompactedType,
    keyword_keys::KeywordKeys,
    name_facts::NamedTerms,
    node_target::{NodeIdentifier, NodeTarget},
    reserved_selections::ReservedSelections,
    reserved_terms::{IriTerm, reserved},
    selected_for::{Property, TypeName},
    selection::{SelectedTerm, Selection, TypeValue},
    term_context::scoped_contexts::ScopedContexts,
    undecidable::Undecidable,
    value_rule::ValueRule,
    value_shape::{NodeIdentity, ShapeClass, ValueShape},
};
use andromeda_json_literal::processor_json::read_processor_json;
use andromeda_jsonld::engine::compaction_context::CompactionContext;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use andromeda_ngsi_ld_representation::compact_node::context_node::ContextNode;
use jsonld::{
    BlankIdBuf,
    Container,
    ContainerKind,
    Context,
    Id,
    IriBuf,
    Options,
    Term,
    ValidId,
    Value,
    compaction::{
        IriConfusedWithPrefix,
        Options as CompactionOptions,
        ValueHint,
        compact_iri,
        compact_iri_with_hint,
        compact_node_reference,
        compact_value,
        values_as_array,
    },
    rdfx::vocabulary::no_vocabulary,
};
use std::sync::Arc;

/// The container kinds whose map the walk does not write.
const MAP_CONTAINERS: [ContainerKind; 4] = [ContainerKind::Index, ContainerKind::Id, ContainerKind::Type, ContainerKind::Graph];

/// One processed context, with the answers one request has had from it so
/// far.
#[derive(Debug)]
pub(crate) struct TermContext {
    /// The processed context every decision is taken in.
    context: Arc<CompactionContext>,
    /// The options the processor compacts with.
    options: CompactionOptions,
    /// The keys the keywords are written under.
    keywords: KeywordKeys,
    /// The answers for the members and types NGSI-LD reserves.
    reserved: Box<ReservedSelections>,
    /// The answers for the names the model holds as text.
    names: NamedTerms,
    /// The contexts the scoped contexts of its terms make of it.
    scopes: ScopedContexts,
}

impl TermContext {
    /// Ask `context` with the options the processor compacts with.
    pub(crate) fn new(context: Arc<CompactionContext>) -> TermContext {
        let options = Options::<IriBuf>::default().compaction_options();
        TermContext {
            keywords: KeywordKeys::of(context.active_context(), options),
            context,
            options,
            reserved: ReservedSelections::boxed(),
            names: NamedTerms::new(),
            scopes: ScopedContexts::default(),
        }
    }

    /// `node`, compacted under the context, read as the compact model reads
    /// it: without the containers of the context's terms, each member under
    /// the core term its name stands for.
    pub(crate) fn read<N>(&self, node: N) -> ContextNode<'_, N> {
        self.context.terms().reading().read(node)
    }

    /// The active context.
    pub(crate) fn context(&self) -> &Context<IriBuf, BlankIdBuf> {
        self.context.active_context()
    }

    /// The keys the keywords are written under.
    pub(crate) const fn keywords(&self) -> &KeywordKeys {
        &self.keywords
    }

    /// The key an attribute is written under for one of its instance nodes.
    ///
    /// An instance node carries no `@id`, so the selection is the same for
    /// every instance of the attribute.
    pub(crate) fn attribute_key(&self, name: &str) -> Selection {
        self.names.with(name, |facts| {
            facts.attribute_key(|term| if_property(term, || self.selected(term, ValueShape::Node(None))))
        })
    }

    /// The key `property` is written under for `value` (JSON-LD 1.1 API
    /// section 6.2.2 term selection), remembered for the request by the
    /// shape of the value.
    ///
    /// # Errors
    ///
    /// Returns the [`Undecidable`] reason when the selected term carries a
    /// scoped context, nests its values, or keys them in a map container, or
    /// when an IRI is confused with a prefix.
    pub(crate) fn select(&self, property: Property<'_>, value: ValueShape<'_>) -> Selection {
        let Some(shape) = value.shape(|target| self.identity_of(target.term())) else {
            return self.select_directly(property, value);
        };
        match property {
            Property::Reserved(member) => match ShapeClass::of(shape) {
                Some(class) => self.reserved.member_key(member, class, || self.selected(reserved().member(member), value)),
                None => self.names.with(reserved().member(member).as_str(), |facts| {
                    facts.member_key(shape, |term| self.selected(term, value))
                }),
            },
            Property::Attribute(name) => self.names.with(name, |facts| {
                if_property(facts.term(), || facts.member_key(shape, |term| self.selected(term, value)))
            }),
            Property::Member(name) => self.names.with(name, |facts| facts.member_key(shape, |term| self.selected(term, value))),
            Property::Keyword(keyword) => self.selected(&Term::Keyword(keyword), value),
        }
    }

    /// What an `@type` value compacts to, refused when it is a term carrying
    /// a type-scoped context, remembered for the request.
    pub(crate) fn type_value(&self, name: TypeName<'_>) -> TypeValue {
        match name {
            TypeName::Family(family) => self
                .reserved
                .family_type(family, || Ok(self.compacted_type(reserved().family(family))?.map(CompactedType::from))),
            TypeName::Geometry(geometry_type) => self.reserved.geometry_type(geometry_type, || {
                Ok(self.compacted_type(reserved().geometry_type(geometry_type))?.map(CompactedType::from))
            }),
            TypeName::Named(name) => self.names.with(name, |facts| {
                facts.type_value(|term| Ok(self.compacted_type(term)?.map(CompactedType::checked)))
            }),
        }
    }

    /// The `@id` a name the model holds as text stands for, parsed once per
    /// request.
    pub(crate) fn named_target(&self, name: &str) -> NodeTarget {
        NodeTarget::Shared(self.names.shared(name))
    }

    /// The datatype a literal's `@type` text names.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnrepresentableValue`] for a datatype that is
    /// not an IRI.
    pub(crate) fn datatype(&self, name: &str) -> Result<IriBuf, Undecidable> {
        self.names.with(name, |facts| match facts.term() {
            Term::Id(Id::Valid(ValidId::Iri(iri))) => Ok(iri.clone()),
            Term::Id(Id::Valid(ValidId::Blank(_)) | Id::Invalid(_)) | Term::Null | Term::Keyword(_) => Err(Undecidable::UnrepresentableValue),
        })
    }

    /// A node reference to `target` compacted under `key`; remembered when
    /// the target is a name the request parsed, whose references recur.
    pub(crate) fn reference_value<'a>(&self, target: &NodeTarget, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match target {
            NodeTarget::Owned(term) => self.compacted_reference(term, key.key()),
            NodeTarget::Shared(facts) => facts.reference_value(key.key(), || self.compacted_reference(facts.term(), key.key())),
        }
    }

    /// The key `property` is written under for a value of the shape `hint`
    /// describes, asked of the library.
    ///
    /// # Errors
    ///
    /// As [`TermContext::select`].
    pub(crate) fn property_key(&self, property: &IriTerm, hint: ValueHint<'_, IriBuf, BlankIdBuf>) -> Result<Option<Arc<str>>, Undecidable> {
        let key = self.walked_property_key(property, hint)?;
        if key.as_deref().is_some_and(|key| self.carries_scoped_context(key)) {
            return Err(Undecidable::PropertyScopedContext);
        }
        Ok(key)
    }

    /// The key `property` is written under for a value of the shape `hint`
    /// describes, as [`TermContext::property_key`] selects it, its term
    /// admitted when it carries a scoped context: the walk compacts the value
    /// in the context that makes of this one.
    ///
    /// # Errors
    ///
    /// As [`TermContext::property_key`], save the scoped context.
    fn walked_property_key(&self, property: &IriTerm, hint: ValueHint<'_, IriBuf, BlankIdBuf>) -> Result<Option<Arc<str>>, Undecidable> {
        let key = compact_iri_with_hint(no_vocabulary(), self.context(), property, hint, true, false, self.options).map_err(confused)?;
        if let Some(key) = &key {
            self.admit_property_term(key)?;
        }
        Ok(key)
    }

    /// What an `@id` value compacts to: the IRI it is, or a compact IRI a
    /// prefix term makes of it. The processed context holds no base IRI, so no
    /// `@id` is made relative.
    pub(crate) fn identifier(&self, id: &IriTerm) -> Result<Option<Arc<str>>, Undecidable> {
        compact_iri(no_vocabulary(), self.context(), id, false, false, self.options).map_err(confused)
    }

    /// Whether the `@id` value `id` is known to be its own IRI compaction with
    /// `vocab` false (JSON-LD 1.1 API, IRI Compaction): no prefix term's IRI
    /// mapping starts it, so no compact IRI is made of it, and its scheme is no
    /// term, which the library refuses as an IRI confused with a prefix. The
    /// processed context holds no base IRI to make it relative to. The check
    /// is sufficient, not necessary: an identifier it leaves out is compacted
    /// by the library.
    pub(crate) fn is_own_identifier_compaction(&self, id: &Uri) -> bool {
        let id = id.as_str();
        let context = self.context();
        id.split_once(':').is_some_and(|(scheme, _)| !context.contains_term(scheme))
            && !context
                .prefix_terms()
                .iter()
                .any(|(_, mapping)| id.strip_prefix(mapping.as_str()).is_some_and(|suffix| !suffix.is_empty()))
    }

    /// A value object compacted under `key` (JSON-LD 1.1 API section 6.3):
    /// its bare `@value` where the key's rule says so, by the processor
    /// otherwise.
    pub(crate) fn value<'a>(&self, value: &Value<IriBuf>, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match key.values().bare(value) {
            Some(bare) => Ok(bare),
            None => self.processor_value(value, key.key()),
        }
    }

    /// A value object compacted under `key` by the processor.
    pub(crate) fn processor_value<'a>(&self, value: &Value<IriBuf>, key: &str) -> Result<Compacted<'a>, Undecidable> {
        compact_value(no_vocabulary(), value, None, self.context(), Some(key), self.options)
            .map(|compacted| read_processor_json(compacted, &mut ProcessorCompacted))
            .map_err(confused)
    }

    /// A node reference compacted under `key`.
    pub(crate) fn node_reference<'a>(&self, id: &NodeIdentifier, key: &str) -> Result<Compacted<'a>, Undecidable> {
        compact_node_reference(no_vocabulary(), id, None, self.context(), Some(key), self.options)
            .map(|compacted| read_processor_json(compacted, &mut ProcessorCompacted))
            .map_err(confused)
    }

    /// Whether a single-element array is written as its element.
    pub(crate) const fn compacts_arrays(&self) -> bool {
        self.options.compact_arrays
    }

    /// The key `property` is written under for `value`, asked of the library
    /// without remembering it.
    fn select_directly(&self, property: Property<'_>, value: ValueShape<'_>) -> Selection {
        match property {
            Property::Reserved(member) => self.selected(reserved().member(member), value),
            Property::Attribute(name) => self.names.with(name, |facts| if_property(facts.term(), || self.selected(facts.term(), value))),
            Property::Member(name) => self.names.with(name, |facts| self.selected(facts.term(), value)),
            Property::Keyword(keyword) => self.selected(&Term::Keyword(keyword), value),
        }
    }

    /// The key `property` is written under for `value`, with what its term
    /// definition says of the values placed under it.
    fn selected(&self, property: &IriTerm, value: ValueShape<'_>) -> Selection {
        let Some(key) = self.walked_property_key(property, value.hint()?)? else {
            return Ok(None);
        };
        let container = self.container(&key);
        let form = ArrayForm::from(values_as_array(container, &key, self.options.compact_arrays));
        let values = ValueRule::of(self.context(), &key);
        let scope = self.key_scope(&key);
        Ok(Some(SelectedTerm::new(CompactedKey::checked(key), container, form, values, scope)))
    }

    /// What term selection reads off a node's `@id`, or `None` when only the
    /// library can tell.
    ///
    /// The IRI compaction algorithm prefers a `@vocab`-typed term for a node
    /// whose `@id` compacts to a term with that `@id` as its IRI mapping. The
    /// inverse context holds every term definition under its IRI mapping, so
    /// an `@id` it has no entry for is no such term without being compacted.
    /// Compacting it would still be refused as an IRI confused with a prefix
    /// when its scheme is a term, which the library then raises from the
    /// selection itself, so such an `@id` is left to it.
    fn identity_of(&self, id: &IriTerm) -> Option<NodeIdentity> {
        let context = self.context();
        if context.inverse().get(id).is_none() {
            let confusable = id.as_iri().is_some_and(|iri| context.contains_term(iri.scheme()));
            return (!confusable).then_some(NodeIdentity::IdIsNotTerm);
        }
        let compacted = compact_iri(no_vocabulary(), context, id, true, false, self.options).ok()?;
        let is_term = compacted
            .as_deref()
            .and_then(|term| context.get(term))
            .and_then(|definition| definition.value())
            .is_some_and(|mapping| mapping == id);
        Some(if is_term { NodeIdentity::IdIsTerm } else { NodeIdentity::IdIsNotTerm })
    }

    /// What an `@type` value compacts to, refused when it is a term carrying
    /// a type-scoped context.
    fn compacted_type(&self, ty: &IriTerm) -> Result<Option<Arc<str>>, Undecidable> {
        let term = compact_iri(no_vocabulary(), self.context(), ty, true, false, self.options).map_err(confused)?;
        let type_scoped = term
            .as_deref()
            .and_then(|term| self.context().get(term))
            .is_some_and(|definition| definition.context().is_some());
        if type_scoped {
            return Err(Undecidable::TypeScopedContext);
        }
        Ok(term)
    }

    /// A node reference to `target` compacted under `key`.
    fn compacted_reference<'a>(&self, target: &IriTerm, key: &str) -> Result<Compacted<'a>, Undecidable> {
        let Term::Id(id) = target else {
            return Err(Undecidable::UnrepresentableValue);
        };
        self.node_reference(id, key)
    }

    /// The container mapping of the term `key`.
    fn container(&self, key: &str) -> Container {
        self.context().get(key).map_or(Container::None, |definition| definition.container())
    }

    /// Refuse a selected property term whose definition makes compaction
    /// depend on more than the term and its scoped context.
    fn admit_property_term(&self, key: &str) -> Result<(), Undecidable> {
        let Some(definition) = self.context().get(key) else {
            return Ok(());
        };
        if definition.nest().is_some() {
            return Err(Undecidable::NestedTerm);
        }
        let container = definition.container();
        if MAP_CONTAINERS.into_iter().any(|kind| container.contains(kind)) {
            return Err(Undecidable::MapContainer);
        }
        Ok(())
    }
}

/// What `select` answers when an attribute's expanded name names a property,
/// an IRI or a blank node identifier, and no key when it names anything else:
/// member expansion drops such a name.
fn if_property(name: &IriTerm, select: impl FnOnce() -> Selection) -> Selection {
    let names_property = match name {
        Term::Id(id) => id.is_valid(),
        Term::Null | Term::Keyword(_) => false,
    };
    if names_property { select() } else { Ok(None) }
}

/// The walk's reading of an IRI the library cannot write.
pub(crate) const fn confused(_: IriConfusedWithPrefix) -> Undecidable {
    Undecidable::ConfusedIri
}
