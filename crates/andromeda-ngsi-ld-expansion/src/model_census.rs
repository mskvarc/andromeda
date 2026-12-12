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
//! written for the processor, with no decoded value, and the walk declines the
//! instance holding it. A member held in the place of the family's value
//! member is counted by that member's rule all the same. A held Property
//! `value` or `valueList` is expanded as the walk expands a value, under the
//! term it was written with, in the scope the walk reads the instance in: a
//! `@list` container adds its list object and a term typed `@json` keeps one
//! literal, as the census counts them. Where the walk has no such scope or
//! declines the term, it is counted from its written form. A held `object`,
//! `vocab`, `objectList`, `languageMap` or entity `scope` is counted by the
//! census rule for the member, applied to its written text. A held geometry
//! or JSON literal counts nothing, as a decoded one does. A `location`,
//! `observationSpace` or `operationSpace` held at the top of an entity is read
//! as the attribute it stands for, under the request's aliases, and counted as
//! the others are; one that reads as no attribute is counted from its written
//! form.

use crate::{
    compact_walk::object::NodeBuilder,
    decline::Decline,
    error::ExpansionError,
    literal_values::count_literal,
    term_scope::TermScope,
    typed_walk::{
        attribute_scope,
        instance::{add_json, expanded},
        member_census,
    },
    written_member::{WrittenMember, WrittenMemberRef},
};
use andromeda_jsonld::engine::expansion_context::ExpansionContext;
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
use andromeda_ngsi_ld_representation::{
    compact_node::context_reading::ContextReading,
    payload_budget::PayloadBudgetExceeded,
    redefined_members::{RedefinedMember, RedefinedMembers},
};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// The count of one write's values against the entity value limit.
pub(crate) struct ModelCensus<'c> {
    /// The values counted so far.
    tally: ValueTally,
    /// The root scope the walk reads the write's attributes in; `None` for a
    /// context that does not propagate, which the walk does not model.
    root: Option<TermScope<'c>>,
    /// The terms of the request context a member held as written is read
    /// through.
    reading: ContextReading<'c>,
}

impl<'c> ModelCensus<'c> {
    /// A census of nothing yet, under `limit`, of a write read under
    /// `context`.
    pub(crate) fn new(limit: JsonValueLimit, context: &'c ExpansionContext) -> ModelCensus<'c> {
        ModelCensus {
            tally: ValueTally::new(limit),
            root: TermScope::root(context).ok(),
            reading: context.reading(),
        }
    }

    /// Count an entity.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadBudgetExceeded::EntityJsonValues`] once the count
    /// passes the limit.
    pub(crate) fn entity<M: WrittenMember>(&self, entity: &Entity<M>) -> Result<(), ExpansionError> {
        self.scope(entity.scope.as_ref())?;
        self.held_scope(&entity.redefined)?;
        let scope = self.root.and_then(|root| attribute_scope(root, Some(&entity.type_)));
        self.held_attributes::<M>(scope.as_ref(), &entity.redefined)?;
        entity
            .attribute_members()
            .try_for_each(|(name, member)| self.named_member(scope.as_ref(), name, member))
    }

    /// Count an entity fragment.
    ///
    /// # Errors
    ///
    /// As [`ModelCensus::entity`].
    pub(crate) fn entity_patch<M: WrittenMember>(&self, patch: &EntityPatch<M>) -> Result<(), ExpansionError> {
        self.scope(patch.scope.as_ref())?;
        self.held_scope(&patch.redefined)?;
        let scope = self.root.and_then(|root| attribute_scope(root, patch.type_.as_ref()));
        self.held_attributes::<M>(scope.as_ref(), &patch.redefined)?;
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
            |tally| expanded(member, &scope.counting_into(Some(tally)), name).map(|_expanded| ()),
            || self.member(Some(scope), name, member),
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

    /// Count the entity `scope` held as written for the processor, by the
    /// rule for a decoded one: one per element.
    fn held_scope(&self, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined
            .iter()
            .filter(|member| member.core() == compact_properties::SCOPE)
            .try_for_each(|member| written_census(member_census::listed_text(&self.tally, member.value().text())))
    }

    /// Count the `location`, `observationSpace` and `operationSpace` held as
    /// written at the top of an entity read in `scope`, each read as the
    /// attribute it stands for, from its written form where it reads as none.
    fn held_attributes<M: WrittenMember>(&self, scope: Option<&TermScope<'_>>, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined
            .iter()
            .filter(|member| {
                [
                    compact_properties::LOCATION,
                    compact_properties::OBSERVATION_SPACE,
                    compact_properties::OPERATION_SPACE,
                ]
                .contains(&member.core())
            })
            .try_for_each(|member| match M::from_node(member.core(), self.reading.read(member.value().piece())) {
                Ok(attribute) => self.named_member(scope, member.core(), &attribute),
                Err(_unread) => written_census(count_literal(&self.tally, member.value().text())),
            })
    }

    /// Count the JSON a Property carries as its value.
    fn literal(&self, value: &NgsiLdValue) -> Result<(), ExpansionError> {
        written_census(count_literal(&self.tally, value.literal().piece().text()))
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
    /// family's value, decoded or held as written, then its sub-attributes.
    fn instance(&self, parent: Option<&TermScope<'_>>, name: &str, instance: &Attribute) -> Result<(), ExpansionError> {
        match instance {
            Attribute::Property(property) => property.value.read().map_or(Ok(()), |value| self.literal(value)),
            Attribute::Relationship(relationship) => self.admit(relationship.object.read().map_or(0, member_census::listed)),
            Attribute::VocabProperty(vocab_property) => self.admit(vocab_property.vocab.read().map_or(0, member_census::listed)),
            Attribute::LanguageProperty(language_property) => self.admit(language_property.language_map.read().map_or(0, member_census::language_map)),
            Attribute::ListProperty(list_property) => list_property
                .value_list
                .read()
                .map_or(Ok(()), |values| values.iter().try_for_each(|value| self.literal(value))),
            Attribute::ListRelationship(list_relationship) => self.admit(list_relationship.object_list.read().map_or(0, member_census::object_list)),
            Attribute::GeoProperty(_) | Attribute::JsonProperty(_) => Ok(()),
        }?;
        let scope = instance_scope(parent, name);
        self.held(scope.as_ref(), instance.attribute_type(), &instance.common().redefined)?;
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
        match &instance.value {
            Some(Patched::Set(value)) => self.merge_value(value),
            Some(Patched::Null) | None => Ok(()),
        }?;
        let scope = instance_scope(parent, name);
        self.held(scope.as_ref(), instance.family.unwrap_or(AttributeType::Property), &instance.redefined)?;
        instance
            .sub_attributes
            .iter()
            .try_for_each(|(name, member)| self.merge_member(scope.as_ref(), name.as_str(), member))
    }

    /// Count the value a merge instance sets.
    fn merge_value(&self, value: &MergeValue) -> Result<(), ExpansionError> {
        match value {
            MergeValue::Property(value) => self.literal(value),
            MergeValue::Relationship(object) => self.admit(member_census::listed(object)),
            MergeValue::VocabProperty(vocab) => self.admit(member_census::listed(vocab)),
            MergeValue::LanguageProperty(language_map) => self.admit(member_census::language_map_patch(language_map)),
            MergeValue::ListProperty(values) => values.iter().try_for_each(|value| self.literal(value)),
            MergeValue::ListRelationship(object_list) => self.admit(member_census::object_list(object_list)),
            MergeValue::GeoProperty(_) | MergeValue::JsonProperty(_) => Ok(()),
        }
    }

    /// Count the members of an instance of `family` read in `scope` that are
    /// held as written in the place of the family's value member. A member
    /// held in the place of any other counts nothing, as its decoded
    /// counterpart does.
    fn held(&self, scope: Option<&TermScope<'_>>, family: AttributeType, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined
            .iter()
            .filter(|member| member.core() == family.compact_value_key())
            .try_for_each(|member| self.held_value(scope, family, member))
    }

    /// Count the value member of a `family` instance held as written, by the
    /// census rule of that member.
    fn held_value(&self, scope: Option<&TermScope<'_>>, family: AttributeType, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let text = member.value().text();
        match family {
            AttributeType::Property | AttributeType::ListProperty => self.held_expansion(scope, member),
            AttributeType::Relationship | AttributeType::VocabProperty => written_census(member_census::listed_text(&self.tally, text)),
            AttributeType::ListRelationship => written_census(member_census::object_list_text(&self.tally, text)),
            AttributeType::LanguageProperty => written_census(member_census::language_map_text(&self.tally, text)),
            AttributeType::GeoProperty | AttributeType::JsonProperty => Ok(()),
        }
    }

    /// Count a held Property `value` or `valueList` as the walk counts the
    /// value it expands under the term it was written with, in the instance
    /// `scope`; from its written form where there is no scope or the walk
    /// declines what the term makes of it.
    fn held_expansion(&self, scope: Option<&TermScope<'_>>, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let written = || written_census(count_literal(&self.tally, member.value().text()));
        let Some(scope) = scope else {
            return written();
        };
        self.walked_or_written(
            |tally| {
                add_json(
                    &mut NodeBuilder::default(),
                    &scope.counting_into(Some(tally)).in_value(),
                    member.key().as_str(),
                    member.value().piece(),
                )
            },
            written,
        )
    }
}

/// The scope the walk reads an instance written under `name` in `parent` in:
/// `None` where there is no parent scope, or the walk declines the scoped
/// context `name` declares.
fn instance_scope<'s>(parent: Option<&TermScope<'s>>, name: &str) -> Option<TermScope<'s>> {
    parent.and_then(|parent| parent.object_scope(Some(name)).ok())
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
