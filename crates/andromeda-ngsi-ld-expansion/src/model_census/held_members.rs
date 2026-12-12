//! Counting the members of a write held as written for the JSON-LD processor.
//!
//! A member written under a term that redefines its core term is held as
//! written for the processor, with no decoded value, and the walk declines the
//! instance holding it. Every such member is counted before the processor
//! expands it. A member held in the place of the family's value member is
//! counted by that member's rule. A held Property `value` or `valueList` is
//! expanded as the walk expands a value, under the term it was written with,
//! in the scope the walk reads the instance in: a `@list` container adds its
//! list object and a term typed `@json` keeps one literal, as the census
//! counts them. Where the walk has no such scope or declines the term, it is
//! counted from its written form. A held `object`, `vocab`, `objectList`,
//! `languageMap` or entity `scope` is counted by the census rule for the
//! member, applied to its written text. A held geometry counts nothing, as a
//! decoded one does: its positions count against the position limit. A held
//! `json`, and a held member of any core term the census has no rule for
//! (`unitCode`, `observedAt`, `datasetId`, `expiresAt`, ...), is counted as a
//! held Property `value` is.
//!
//! A `location`, `observationSpace` or `operationSpace` held at the top of an
//! entity is read as the attribute it stands for, under the request's aliases,
//! and counted as the other attributes are; one that reads as no attribute is
//! counted from its written form.

use crate::{
    compact_walk::object::NodeBuilder,
    error::ExpansionError,
    literal_values::count_literal,
    model_census::{ModelCensus, written_census},
    term_scope::TermScope,
    typed_walk::{instance::add_json, member_census},
    written_member::WrittenMember,
};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::redefined_members::{RedefinedMember, RedefinedMembers};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// The entity members that are attributes held at the top of an entity.
const HELD_ATTRIBUTES: [&str; 3] = [
    compact_properties::LOCATION,
    compact_properties::OBSERVATION_SPACE,
    compact_properties::OPERATION_SPACE,
];

impl ModelCensus<'_> {
    /// Count the members held as written at the top of an entity read in
    /// `scope`: `scope` by its census rule, one per element, the attributes as
    /// the attributes they stand for, any other as a held Property `value` is
    /// counted.
    pub(super) fn held_entity_members<M: WrittenMember>(&self, scope: Option<&TermScope<'_>>, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined.iter().try_for_each(|member| {
            if member.core() == compact_properties::SCOPE {
                written_census(member_census::listed_text(&self.tally, member.value().text()))
            } else if HELD_ATTRIBUTES.contains(&member.core()) {
                self.held_attribute::<M>(scope, member)
            } else {
                self.held_expansion(scope, member)
            }
        })
    }

    /// Count an attribute held at the top of an entity read in `scope` as the
    /// attribute it stands for, read under the request's aliases; from its
    /// written form where it reads as none.
    fn held_attribute<M: WrittenMember>(&self, scope: Option<&TermScope<'_>>, member: &RedefinedMember) -> Result<(), ExpansionError> {
        match M::from_node(member.core(), self.reading.read(member.value().piece())) {
            Ok(attribute) => self.named_member(scope, member.core(), &attribute),
            Err(_unread) => written_census(count_literal(&self.tally, member.value().text())),
        }
    }

    /// Count the members of an instance of `family` read in `scope` that are
    /// held as written: the family's value member by its census rule, any
    /// other as a held Property `value` is counted.
    pub(super) fn held(&self, scope: Option<&TermScope<'_>>, family: AttributeType, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined.iter().try_for_each(|member| {
            if member.core() == family.compact_value_key() {
                self.held_value(scope, family, member)
            } else {
                self.held_expansion(scope, member)
            }
        })
    }

    /// Count the value member of a `family` instance held as written, by the
    /// census rule of that member.
    fn held_value(&self, scope: Option<&TermScope<'_>>, family: AttributeType, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let text = member.value().text();
        match family {
            AttributeType::Property | AttributeType::ListProperty | AttributeType::JsonProperty => self.held_expansion(scope, member),
            AttributeType::Relationship | AttributeType::VocabProperty => written_census(member_census::listed_text(&self.tally, text)),
            AttributeType::ListRelationship => written_census(member_census::object_list_text(&self.tally, text)),
            AttributeType::LanguageProperty => written_census(member_census::language_map_text(&self.tally, text)),
            AttributeType::GeoProperty => Ok(()),
        }
    }

    /// Count a held member as the walk counts the value it expands under the
    /// term it was written with, in the instance `scope`; from its written
    /// form where there is no scope or the walk declines what the term makes
    /// of it.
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
