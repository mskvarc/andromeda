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
//! member, applied to its written text. A held geometry counts no value, as a
//! decoded one does: its positions are counted from its text against the
//! position limit, when the census has one, and a geometry past it refuses
//! the write before anything is expanded (clause 6.3.2). A held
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
    literal_values::{ListedValue, count_literal},
    model_census::{ModelCensus, count_written, refusal, written_census},
    term_scope::TermScope,
    typed_walk::{instance::add_json, member_census},
    value_count::CountSpan,
    written_member::WrittenMember,
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_ngsi_ld_geometry::{
    geometry_census::{GeometryCensusError, GeometryCensusLimits, GeometryOverLimit, PositionCount, text_coordinates_census},
    geometry_member::GeometryMember,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};
use andromeda_ngsi_ld_representation::{
    payload_budget::{GeometryOwner, PayloadBudgetExceeded},
    redefined_members::{RedefinedMember, RedefinedMembers},
};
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
    /// held as written, the instance written under `name`: the family's value
    /// member by its census rule, any other as a held Property `value` is
    /// counted.
    pub(super) fn held(&self, scope: Option<&TermScope<'_>>, name: &str, family: AttributeType, redefined: &RedefinedMembers) -> Result<(), ExpansionError> {
        redefined.iter().try_for_each(|member| {
            if member.core() == family.compact_value_key() {
                self.held_value(scope, name, family, member)
            } else {
                self.held_expansion(scope, member)
            }
        })
    }

    /// Count the value member of a `family` instance written under `name` held
    /// as written, by the census rule of that member.
    fn held_value(&self, scope: Option<&TermScope<'_>>, name: &str, family: AttributeType, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let text = member.value().text();
        match family {
            AttributeType::Property | AttributeType::ListProperty | AttributeType::JsonProperty => self.held_expansion(scope, member),
            AttributeType::Relationship | AttributeType::VocabProperty => written_census(member_census::listed_text(&self.tally, text)),
            AttributeType::ListRelationship => written_census(member_census::object_list_text(&self.tally, text)),
            AttributeType::LanguageProperty => written_census(member_census::language_map_text(&self.tally, text)),
            AttributeType::GeoProperty => self.held_geometry(name, member),
        }
    }

    /// Hold the geometry of the `GeoProperty` written under `name`, held as
    /// written, to the position limit: its positions counted from its text,
    /// building nothing, the lists they are nested in against the entity value
    /// limit. A census with no position limit holds it to nothing.
    fn held_geometry(&self, name: &str, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let Some(positions) = self.positions else {
            return Ok(());
        };
        let limits = GeometryCensusLimits {
            positions,
            values: self.tally.limit(),
        };
        let past_positions = || {
            ExpansionError::PayloadBudget(PayloadBudgetExceeded::GeometryPositions {
                owner: name.parse::<AttributeName>().map_or(GeometryOwner::Unnamed, GeometryOwner::Attribute),
                limit: positions,
            })
        };
        match geometry_positions(member.value().piece(), limits) {
            Ok(count) if positions.admits(PositionCount::new(count)) => Ok(()),
            Ok(_) | Err(GeometryCensusError::OverLimit(GeometryOverLimit::Positions { .. })) => Err(past_positions()),
            Err(GeometryCensusError::OverLimit(GeometryOverLimit::Values { limit })) => Err(refusal(limit)),
            Err(GeometryCensusError::Syntax(error)) => Err(ExpansionError::CompactDocument(error)),
        }
    }

    /// Count a held member as the walk counts the value it expands under the
    /// term it was written with, in the instance `scope`; from its written
    /// form where there is no scope or the walk declines what the term makes
    /// of it.
    fn held_expansion(&self, scope: Option<&TermScope<'_>>, member: &RedefinedMember) -> Result<(), ExpansionError> {
        let listed = match scope {
            Some(scope) if scope.is_list_term(member.key().as_str()) => ListedValue::UnderListTerm,
            Some(_) | None => ListedValue::Plain,
        };
        let written = || written_census(count_written(&self.tally, scope, listed, member.value().text()));
        let Some(scope) = scope else {
            return written();
        };
        self.walked_or_written(
            |tally| {
                add_json(
                    &mut NodeBuilder::default(),
                    &scope.counting_into(Some(tally), CountSpan::Document).in_value(),
                    member.key().as_str(),
                    member.value().piece(),
                )
            },
            written,
        )
    }
}

/// The positions of the `GeoJSON` geometry `geometry`: those of its
/// `coordinates`, or of every geometry of its `geometries`, each counted
/// within `limits`; none for a value that holds neither.
fn geometry_positions(geometry: JsonPiece<'_>, limits: GeometryCensusLimits) -> Result<usize, GeometryCensusError> {
    let [coordinates, geometries] = geometry
        .members_named([GeometryMember::Coordinates.as_str(), GeometryMember::Geometries.as_str()])
        .unwrap_or_default();
    if let Some(coordinates) = coordinates {
        return text_coordinates_census(coordinates.text(), limits).map(PositionCount::get);
    }
    geometries.and_then(JsonPiece::elements).map_or(Ok(0), |geometries| {
        geometries
            .into_iter()
            .try_fold(0_usize, |counted, part| Ok(counted.saturating_add(geometry_positions(part, limits)?)))
    })
}
