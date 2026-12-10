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
//! is counted from its written form under no context: a Property `value` or
//! `valueList` by [`crate::literal_values`], the members whose expansion does
//! not map one to one onto the census by [`crate::typed_walk::member_census`],
//! and nothing for the rest, a member held as written for the processor among
//! them. Without the context that count cannot tell which members expansion
//! drops or folds, so it can count values the census does not.

use crate::{
    decline::Decline,
    error::ExpansionError,
    literal_values::count_literal,
    term_scope::TermScope,
    typed_walk::{attribute_scope, instance::expanded, member_census},
    written_member::{WrittenMember, WrittenMemberRef},
};
use andromeda_jsonld::engine::expansion_context::ExpansionContext;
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
use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueLimit, ValueTally};
use andromeda_ngsi_ld_representation::payload_budget::PayloadBudgetExceeded;

/// The count of one write's values against the entity value limit.
pub(crate) struct ModelCensus<'c> {
    /// The values counted so far.
    tally: ValueTally,
    /// The root scope the walk reads the write's attributes in; `None` for a
    /// context that does not propagate, which the walk does not model.
    root: Option<TermScope<'c>>,
}

impl<'c> ModelCensus<'c> {
    /// A census of nothing yet, under `limit`, of a write read under
    /// `context`.
    pub(crate) fn new(limit: JsonValueLimit, context: &'c ExpansionContext) -> ModelCensus<'c> {
        ModelCensus {
            tally: ValueTally::new(limit),
            root: TermScope::root(context).ok(),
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
        let scope = self.root.and_then(|root| attribute_scope(root, Some(&entity.type_)));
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
        let scope = self.root.and_then(|root| attribute_scope(root, patch.type_.as_ref()));
        patch
            .attribute_members()
            .try_for_each(|(name, member)| self.named_member(scope.as_ref(), name, member))
    }

    /// Count the one attribute member of an attribute fragment, from its
    /// written form: the walk declined this very member.
    ///
    /// # Errors
    ///
    /// As [`ModelCensus::entity`].
    pub(crate) fn attribute<M: WrittenMember>(&self, member: &M) -> Result<(), ExpansionError> {
        self.member(member)
    }

    /// Count the attribute member written under `name`: as the walk counts it
    /// where the walk reads it in `scope`, from its written form where it
    /// does not.
    fn named_member<M: WrittenMember>(&self, scope: Option<&TermScope<'_>>, name: &str, member: &M) -> Result<(), ExpansionError> {
        let Some(scope) = scope else {
            return self.member(member);
        };
        // The walk counts into a tally of its own, so what it counted before
        // declining the member is not counted again from the written form.
        let counted = self.tally.counted().get();
        let walked = ValueTally::new(self.tally.limit());
        walked.admit(counted).map_err(|exceeded| refusal(exceeded.limit))?;
        match expanded(member, &scope.counting_into(Some(&walked)), name) {
            Ok(_expanded) => self.admit(walked.counted().get().saturating_sub(counted)),
            Err(Decline::ValueLimit) => Err(refusal(self.tally.limit())),
            Err(_declined) => self.member(member),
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

    /// Count the JSON a Property carries as its value.
    fn literal(&self, value: &NgsiLdValue) -> Result<(), ExpansionError> {
        count_literal(&self.tally, value.literal().piece().text())
    }

    /// Count one attribute member of an entity or of a merge fragment.
    fn member<M: WrittenMember>(&self, member: &M) -> Result<(), ExpansionError> {
        match member.written() {
            WrittenMemberRef::Attribute(member) => self.attribute_member(member),
            WrittenMemberRef::Merge(member) => self.merge_member(member),
        }
    }

    /// Count the instances of an entity's attribute member.
    fn attribute_member(&self, member: &AttributeValue) -> Result<(), ExpansionError> {
        match member {
            AttributeValue::Single(instance) => self.instance(instance),
            AttributeValue::Multiple(instances) => instances.iter().try_for_each(|instance| self.instance(instance)),
            AttributeValue::NgsiLdNull => Ok(()),
        }
    }

    /// Count one attribute instance: its own family's value, then its
    /// sub-attributes.
    fn instance(&self, instance: &Attribute) -> Result<(), ExpansionError> {
        // A value member held as written for the processor is counted by no
        // rule the census shares, so it counts nothing here.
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
        self.sub_attributes(instance.common())
    }

    /// Count the sub-attributes of an instance.
    fn sub_attributes(&self, common: &CommonAttributeFields) -> Result<(), ExpansionError> {
        common.sub_attributes.values().try_for_each(|member| self.attribute_member(member))
    }

    /// Count the instances of a merge fragment's attribute member.
    fn merge_member(&self, member: &MergeMember) -> Result<(), ExpansionError> {
        match member {
            MergeMember::Single(instance) => self.merge_instance(instance),
            MergeMember::Multiple(instances) => instances.iter().try_for_each(|instance| self.merge_instance(instance)),
            MergeMember::NgsiLdNull => Ok(()),
        }
    }

    /// Count one merge instance: the value it sets, then its sub-attributes.
    fn merge_instance(&self, instance: &MergeInstance) -> Result<(), ExpansionError> {
        match &instance.value {
            Some(Patched::Set(value)) => self.merge_value(value),
            Some(Patched::Null) | None => Ok(()),
        }?;
        instance.sub_attributes.values().try_for_each(|member| self.merge_member(member))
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
}

/// The clause 6.3.2 refusal of a write whose count passed `limit`.
const fn refusal(limit: JsonValueLimit) -> ExpansionError {
    ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit })
}
