//! Counting the values of a write from the typed compact model, before the
//! JSON-LD processor expands it.
//!
//! The typed walk counts as it expands and stops at the first value past the
//! entity value limit, but it leaves a request it does not model to the
//! processor, which counts nothing and builds its whole expanded document
//! first. A decline is not one the client can be denied: any body can carry a
//! context feature the walk declines. So a declined request is counted here,
//! from the model the transport already decoded, before the processor is
//! handed it (clause 6.3.2).
//!
//! The walk declines a whole request at the first member it does not model,
//! and the other attributes are usually ones it does. So each attribute is
//! walked again on its own under the request context: one the walk reads is
//! counted as the typed path counts it, so a member the context drops counts
//! nothing and a value it keeps as one JSON literal counts once, never more
//! than the document census counts for it.
//!
//! An attribute the walk declines, and every attribute of an entity whose
//! context does not propagate or whose type declares a type-scoped context,
//! is counted from its written form: a Property `value` or `valueList` by
//! [`crate::literal_values`], the members whose expansion does not map one to
//! one onto the census by [`crate::typed_walk::member_census`], and nothing
//! for a geometry or a JSON literal, which the census does not count by value.
//! Without the context that count cannot tell which members expansion drops
//! or folds, so it can count values the census does not.
//!
//! A member written under a term that redefines its core term is held as
//! written for the processor, with no decoded value, and is counted all the
//! same, before anything is expanded. An instance carrying an inline Linked
//! Entity, which no write keeps, is refused before it is expanded.
//!
//! A document a peer sent is counted by the same rules, its output-only members
//! with it ([`output_members`]), and a Temporal Evolution instance by instance.

use crate::{
    decline::Decline,
    error::ExpansionError,
    literal_values::{ListedValue, count_literal, count_literal_under},
    model_census::{inline_entity::refuse_inline_entity, output_members::DocumentOrigin},
    term_scope::TermScope,
    typed_walk::{
        attribute_scope,
        instance::{count_instance, expanded},
        member_census,
    },
    value_count::CountSpan,
    written_member::{WrittenMember, WrittenMemberRef},
};
use andromeda_jsonld::engine::expansion_context::ExpansionContext;
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_model::{
    attribute::{
        common_fields::CommonAttributeFields,
        instance::{Attribute, AttributeValue},
        merge_instance::MergeInstance,
        merge_member::MergeMember,
        merge_value::MergeValue,
        patched::Patched,
        value::NgsiLdValue,
    },
    entity::{Entity, EntityPatch},
    scope_member::ScopeMember,
};
use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueLimit, ValueCensusError, ValueTally};
use andromeda_ngsi_ld_representation::{compact_node::context_reading::ContextReading, payload_budget::PayloadBudgetExceeded};

mod held_members;
mod inline_entity;
pub(crate) mod output_members;

/// The count of one document's values against the entity value limit.
pub(crate) struct ModelCensus<'c> {
    /// The values counted so far.
    tally: ValueTally,
    /// The root scope the walk reads the write's attributes in; `None` for a
    /// context that does not propagate, which the walk does not model.
    root: Option<TermScope<'c>>,
    /// The terms of the request context a member held as written is read
    /// through.
    reading: ContextReading<'c>,
    /// The most positions a geometry held as written may hold; `None` holds
    /// it to nothing.
    positions: Option<GeometryPositionLimit>,
    /// Who wrote the document.
    origin: DocumentOrigin,
}

impl<'c> ModelCensus<'c> {
    /// A census of nothing yet, under `limit`, of a write read under
    /// `context`, a geometry held as written held to `positions`.
    pub(crate) fn new(limit: JsonValueLimit, positions: Option<GeometryPositionLimit>, context: &'c ExpansionContext) -> ModelCensus<'c> {
        ModelCensus {
            tally: ValueTally::new(limit),
            root: TermScope::root(context).ok(),
            reading: context.reading(),
            positions,
            origin: DocumentOrigin::Written,
        }
    }

    /// The same census, of a document of `origin`.
    pub(crate) const fn of(self, origin: DocumentOrigin) -> ModelCensus<'c> {
        ModelCensus { origin, ..self }
    }

    /// Count an entity.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadBudgetExceeded::EntityJsonValues`] once the count
    /// passes the limit.
    pub(crate) fn entity<M: WrittenMember>(&self, entity: &Entity<M>) -> Result<(), ExpansionError> {
        self.scope(entity.scope.as_ref())?;
        let scope = self.root.and_then(|root| attribute_scope(root, Some(&entity.type_)));
        self.held_entity_members::<M>(scope.as_ref(), &entity.redefined)?;
        entity
            .attribute_members()
            .try_for_each(|(name, member)| self.named_member(scope.as_ref(), name, member))
    }

    /// Count the Temporal Evolution of an entity, the values of each instance on
    /// their own: a history grows with every instance recorded.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadBudgetExceeded::EntityJsonValues`] once the count of
    /// one instance passes the limit.
    pub(crate) fn temporal(&self, entity: &Entity<AttributeValue>) -> Result<(), ExpansionError> {
        let scope = self.root.and_then(|root| attribute_scope(root, Some(&entity.type_)));
        self.held_entity_members::<AttributeValue>(scope.as_ref(), &entity.redefined)?;
        entity.attribute_members().try_for_each(|(name, member)| {
            member.instances().try_for_each(|instance| {
                self.tally.restart();
                self.named_instance(scope.as_ref(), name, instance)
            })
        })
    }

    /// Count an entity fragment.
    ///
    /// # Errors
    ///
    /// As [`ModelCensus::entity`].
    pub(crate) fn entity_patch<M: WrittenMember>(&self, patch: &EntityPatch<M>) -> Result<(), ExpansionError> {
        self.scope(patch.scope.as_ref())?;
        let scope = self.root.and_then(|root| attribute_scope(root, patch.type_.as_ref()));
        self.held_entity_members::<M>(scope.as_ref(), &patch.redefined)?;
        patch
            .attribute_members()
            .try_for_each(|(name, member)| self.named_member(scope.as_ref(), name, member))
    }

    /// Count the one attribute member of an attribute fragment written for
    /// `attribute`, in the root scope the walk reads such a fragment in.
    ///
    /// # Errors
    ///
    /// As [`ModelCensus::entity`].
    pub(crate) fn attribute<M: WrittenMember>(&self, attribute: &AttributeName, member: &M) -> Result<(), ExpansionError> {
        self.named_member(self.root.as_ref(), attribute.as_str(), member)
    }

    /// Count the attribute member written under `name`: as the walk counts it
    /// where the walk reads it in `scope`, from its written form where it
    /// does not.
    fn named_member<M: WrittenMember>(&self, scope: Option<&TermScope<'_>>, name: &str, member: &M) -> Result<(), ExpansionError> {
        let Some(scope) = scope else {
            return self.member(None, name, member);
        };
        self.walked_or_written(
            |tally| expanded(member, &scope.counting_into(Some(tally), CountSpan::Document), name).map(|_expanded| ()),
            || self.member(Some(scope), name, member),
        )
    }

    /// Count one instance written under `name`, as [`ModelCensus::named_member`]
    /// counts the member holding it.
    fn named_instance(&self, scope: Option<&TermScope<'_>>, name: &str, instance: &Attribute) -> Result<(), ExpansionError> {
        let Some(scope) = scope else {
            return self.instance(None, name, instance);
        };
        self.walked_or_written(
            |tally| count_instance(&scope.counting_into(Some(tally), CountSpan::Document), name, instance),
            || self.instance(Some(scope), name, instance),
        )
    }

    /// Count what `walk` counts into the tally it is handed, or count with
    /// `written` where the walk declines. The walk counts into a tally of its
    /// own, seeded with the count so far, so what it counted before declining
    /// is not counted again by `written`.
    fn walked_or_written(
        &self,
        walk: impl FnOnce(&ValueTally) -> Result<(), Decline>,
        written: impl FnOnce() -> Result<(), ExpansionError>,
    ) -> Result<(), ExpansionError> {
        let counted = self.tally.counted().get();
        let walked = ValueTally::new(self.tally.limit());
        walked.admit(counted).map_err(|exceeded| refusal(exceeded.limit))?;
        match walk(&walked) {
            Ok(()) => self.admit(walked.counted().get().saturating_sub(counted)),
            Err(Decline::ValueLimit) => Err(refusal(self.tally.limit())),
            Err(_declined) => written(),
        }
    }

    /// Count `values` values a member holds by the census rule for it.
    fn admit(&self, values: usize) -> Result<(), ExpansionError> {
        self.tally.admit(values).map_err(|exceeded| refusal(exceeded.limit))
    }

    /// Count the entity `scope`.
    fn scope(&self, member: Option<&ScopeMember>) -> Result<(), ExpansionError> {
        member.map_or(Ok(()), |member| self.admit(member_census::scope(member)))
    }

    /// Count the JSON a Property of an instance read in `scope` carries as
    /// its value, each list its terms with a `@list` container make counted;
    /// under no context where there is no scope.
    fn literal(&self, scope: Option<&TermScope<'_>>, value: &NgsiLdValue) -> Result<(), ExpansionError> {
        written_census(count_written(&self.tally, scope, ListedValue::Plain, value.literal().piece().text()))
    }

    /// Count one attribute member written under `name` in `parent`, of an
    /// entity or of a merge fragment; `parent` is `None` where the walk reads
    /// the member in no scope.
    fn member<M: WrittenMember>(&self, parent: Option<&TermScope<'_>>, name: &str, member: &M) -> Result<(), ExpansionError> {
        match member.written() {
            WrittenMemberRef::Attribute(member) => self.attribute_member(parent, name, member),
            WrittenMemberRef::Merge(member) => self.merge_member(parent, name, member),
        }
    }

    /// Count the instances of an entity's attribute member written under
    /// `name` in `parent`.
    fn attribute_member(&self, parent: Option<&TermScope<'_>>, name: &str, member: &AttributeValue) -> Result<(), ExpansionError> {
        match member {
            AttributeValue::Single(instance) => self.instance(parent, name, instance),
            AttributeValue::Multiple(instances) => instances.iter().try_for_each(|instance| self.instance(parent, name, instance)),
            AttributeValue::NgsiLdNull => Ok(()),
        }
    }

    /// Count one attribute instance written under `name` in `parent`: its own
    /// family's value, decoded or held as written, and its output-only members,
    /// then its sub-attributes.
    fn instance(&self, parent: Option<&TermScope<'_>>, name: &str, instance: &Attribute) -> Result<(), ExpansionError> {
        let scope = instance_scope(parent, name);
        self.output_members(parent, scope.as_ref(), name, instance)?;
        match instance {
            Attribute::Property(property) => property.value.read().map_or(Ok(()), |value| self.literal(scope.as_ref(), value)),
            Attribute::Relationship(relationship) => self.admit(relationship.object.read().map_or(0, member_census::listed)),
            Attribute::VocabProperty(vocab_property) => self.admit(vocab_property.vocab.read().map_or(0, member_census::listed)),
            Attribute::LanguageProperty(language_property) => self.admit(language_property.language_map.read().map_or(0, member_census::language_map)),
            Attribute::ListProperty(list_property) => list_property
                .value_list
                .read()
                .map_or(Ok(()), |values| values.iter().try_for_each(|value| self.literal(scope.as_ref(), value))),
            Attribute::ListRelationship(list_relationship) => self.admit(list_relationship.object_list.read().map_or(0, member_census::object_list)),
            Attribute::GeoProperty(_) | Attribute::JsonProperty(_) => Ok(()),
        }?;
        self.held(scope.as_ref(), name, instance.attribute_type(), &instance.common().redefined)?;
        self.sub_attributes(scope.as_ref(), instance.common())
    }

    /// Count the sub-attributes of an instance read in `scope`.
    fn sub_attributes(&self, scope: Option<&TermScope<'_>>, common: &CommonAttributeFields) -> Result<(), ExpansionError> {
        common
            .sub_attributes
            .iter()
            .try_for_each(|(name, member)| self.attribute_member(scope, name.as_str(), member))
    }

    /// Count the instances of a merge fragment's attribute member written
    /// under `name` in `parent`.
    fn merge_member(&self, parent: Option<&TermScope<'_>>, name: &str, member: &MergeMember) -> Result<(), ExpansionError> {
        match member {
            MergeMember::Single(instance) => self.merge_instance(parent, name, instance),
            MergeMember::Multiple(instances) => instances.iter().try_for_each(|instance| self.merge_instance(parent, name, instance)),
            MergeMember::NgsiLdNull => Ok(()),
        }
    }

    /// Count one merge instance written under `name` in `parent`: the value
    /// it sets, decoded or held as written, then its sub-attributes. An
    /// instance that names no family is read as a Property.
    fn merge_instance(&self, parent: Option<&TermScope<'_>>, name: &str, instance: &MergeInstance) -> Result<(), ExpansionError> {
        refuse_inline_entity(parent, name, None, &instance.redefined)?;
        let scope = instance_scope(parent, name);
        match &instance.value {
            Some(Patched::Set(value)) => self.merge_value(scope.as_ref(), value),
            Some(Patched::Null) | None => Ok(()),
        }?;
        self.held(scope.as_ref(), name, instance.family.unwrap_or(AttributeType::Property), &instance.redefined)?;
        instance
            .sub_attributes
            .iter()
            .try_for_each(|(name, member)| self.merge_member(scope.as_ref(), name.as_str(), member))
    }

    /// Count the value a merge instance read in `scope` sets.
    fn merge_value(&self, scope: Option<&TermScope<'_>>, value: &MergeValue) -> Result<(), ExpansionError> {
        match value {
            MergeValue::Property(value) => self.literal(scope, value),
            MergeValue::Relationship(object) => self.admit(member_census::listed(object)),
            MergeValue::VocabProperty(vocab) => self.admit(member_census::listed(vocab)),
            MergeValue::LanguageProperty(language_map) => self.admit(member_census::language_map_patch(language_map)),
            MergeValue::ListProperty(values) => values.iter().try_for_each(|value| self.literal(scope, value)),
            MergeValue::ListRelationship(object_list) => self.admit(member_census::object_list(object_list)),
            MergeValue::GeoProperty(_) | MergeValue::JsonProperty(_) => Ok(()),
        }
    }
}

/// The scope the walk reads an instance written under `name` in `parent` in:
/// `None` where there is no parent scope, or the walk declines the scoped
/// context `name` declares.
fn instance_scope<'s>(parent: Option<&TermScope<'s>>, name: &str) -> Option<TermScope<'s>> {
    parent.and_then(|parent| parent.object_scope(Some(name)).ok())
}

/// Count the JSON `text`, written as `listed` says, into `tally`: under the
/// `@list` containers of `scope`, or under no context where there is none.
fn count_written(tally: &ValueTally, scope: Option<&TermScope<'_>>, listed: ListedValue, text: &str) -> Result<(), ValueCensusError> {
    match scope {
        Some(scope) => count_literal_under(tally, text, listed, |term| scope.is_list_term(term)),
        None => count_literal(tally, text),
    }
}

/// The outcome of a census rule counting a written member into the tally:
/// the clause 6.3.2 refusal past the limit, or the reader's failure.
fn written_census(counted: Result<(), ValueCensusError>) -> Result<(), ExpansionError> {
    counted.map_err(|failure| match failure {
        ValueCensusError::OverLimit { limit } => refusal(limit),
        ValueCensusError::Syntax(error) => ExpansionError::CompactDocument(error),
    })
}

/// The clause 6.3.2 refusal of a write whose count passed `limit`.
const fn refusal(limit: JsonValueLimit) -> ExpansionError {
    ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit })
}
