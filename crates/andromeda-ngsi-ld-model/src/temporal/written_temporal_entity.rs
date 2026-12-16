//! The Temporal Evolution a client writes (ETSI GS CIM 009 clauses 5.6.11 and
//! 5.6.12), decoded from the text of its body.
//!
//! Two representations may carry the instances (clauses 4.5.7 and 4.5.9): the
//! normalized one, an array of instances per attribute, and the simplified
//! one, an object per `datasetId` holding `[value, instant]` pairs, which is
//! unfolded into the instances the pairs stand for as the body is read
//! ([`crate::temporal::simplified_unfold`]). The Scope is either the paths it
//! names or, being "a temporal representation of a Property" (clause 4.5.6), a
//! history of instances dating the paths; the two are told apart where the
//! body is read, since a reified Scope is recorded beside the entity and the
//! paths are carried by it.
//!
//! A fragment names neither `id` nor `type` where the request path names the
//! evolution (clause 5.6.12.3), so both are optional here and the operation
//! decides what it requires. An attribute whose name the context maps to null
//! is left unread, as expansion drops it (clause 5.5.7).

use crate::{
    attribute::{
        instance::{Attribute, AttributeValue},
        key_screening::{member_segment, screen_keys_in_instances, screen_keys_in_redefined},
        member_decoding::refusal,
        member_value_reading::{present_member, present_member_by},
        structure_budget::{self, Recorded},
    },
    attribute_strip::AttributeStrip,
    entity::EntityPatch,
    entity_type::EntityTypeValue,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    redefined_reading::hold_under,
    request_body::{Bounding, HeldMembers, RequestBody},
    request_node::{NodeRead, read_bounded_request_node, read_request_node},
    scope_member::ScopeMember,
    temporal::simplified_unfold::{Listing, instances_of, instances_of_shape, listed_items},
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    identifier::Identifier,
    time::{date_time::NgsiLdDateTime, rendering::instant_text},
};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::{
        compact_key_error::CompactKeyError,
        member_name::{NameStanding, member_name_reading, screen_member_name},
    },
    compact_node::{CompactNode, NodeKind, NodeMembers, NodeShape, context_reading::ContextReading, produced_node::ProducedNode},
    embedded_context_admission::is_native_json_member,
    expansion_key_terms::ExpansionKeyTerms,
    redefined_members::{RedefinedMember, RedefinedMembers},
    redefining_term::DefinedTerm,
    value_budget::Spent,
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned, ser::SerializeMap};
use std::{collections::HashMap, str::FromStr};

/// The Scope of a written Temporal Evolution.
#[derive(Clone, Debug)]
pub enum WrittenScope {
    /// The Scope paths the entity is in, as clause 4.18 writes them.
    Paths(ScopeMember),
    /// The instances of a reified Scope, each dating the paths it names
    /// (clause 4.5.6).
    Reified(Vec<Attribute>),
}

/// A Temporal Evolution a client wrote.
#[derive(Clone, Debug)]
pub struct WrittenTemporalEntity {
    /// The identifier the body names, when it names one.
    pub id: Option<Identifier>,
    /// The types the body names, when it names any.
    pub type_: Option<EntityTypeValue>,
    /// The Scope the body writes.
    pub scope: Option<WrittenScope>,
    /// The entity expiry the body writes (clause 4.22).
    pub expires_at: Option<DateTime<Utc>>,
    /// The instances each attribute adds, in order, simplified attributes
    /// unfolded.
    pub attrs: IndexMap<AttributeName, Vec<Attribute>>,
    /// The attributes the body wrote as one object rather than as an array of
    /// instances. Reading treats the two alike, as JSON-LD expansion does; only
    /// the Fragment of clause 5.6.14.3, which is "contained by an Array of
    /// exactly one item", tells them apart.
    pub unarrayed: Vec<AttributeName>,
    /// The members written under a term that redefines their core term, held
    /// as written for the JSON-LD processor.
    pub redefined: RedefinedMembers,
}

impl WrittenTemporalEntity {
    /// The Temporal Evolution a compact node is.
    ///
    /// The entity's own system times, which a Context Producer may not supply
    /// (clause 5.2.2), are not read.
    ///
    /// # Errors
    ///
    /// Returns [`NodeReadError::Refused`] for a node that is no object, a
    /// member that does not decode, an attribute named by no attribute name,
    /// an instance no clause admits or an attribute object of the simplified
    /// representation clause 4.5.9 gives no reading of, each located at the
    /// member.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<WrittenTemporalEntity, NodeReadError> {
        let NodeShape::Object(members) = node.shape() else {
            return Err(NodeRefusal::NotAnObject.into());
        };
        let mut written = WrittenTemporalEntity {
            id: None,
            type_: None,
            scope: None,
            expires_at: None,
            attrs: IndexMap::new(),
            unarrayed: Vec::new(),
            redefined: RedefinedMembers::default(),
        };
        let mut costs: HashMap<AttributeName, Spent> = HashMap::new();
        for (name, member) in members {
            let at = |error: NodeReadError| error.within_member(&name);
            if let Some(term) = name.redefining_term() {
                hold_under(&mut written.redefined, term, member)?;
                continue;
            }
            match name.as_ref() {
                keyword::CONTEXT | compact_properties::CREATED_AT | compact_properties::MODIFIED_AT | compact_properties::DELETED_AT => {}
                keyword::ID_ALIAS => written.id = optional(member, RefusedMember::Id).map_err(at)?,
                keyword::TYPE_ALIAS => written.type_ = optional(member, RefusedMember::Type).map_err(at)?,
                compact_properties::EXPIRES_AT => written.expires_at = optional(member, RefusedMember::ExpiresAt).map_err(at)?.map(NgsiLdDateTime::get),
                compact_properties::SCOPE => written.scope = written_scope(member).map_err(at)?,
                attribute => {
                    // The member a later one of the same name replaces is
                    // dropped and gives back what it was recorded for before
                    // the later one is read, so the budget holds what the
                    // entity holds.
                    if written.attrs.shift_remove(attribute).is_some() {
                        structure_budget::refund(member, costs.remove(attribute).unwrap_or_default());
                    }
                    if structure_budget::is_spent(member) {
                        continue;
                    }
                    let attribute_name = AttributeName::from_str(attribute).map_err(|source| at(NodeRefusal::AttributeName(source).into()))?;
                    if member_name_reading(attribute, NameStanding::DocumentTop, member.key_terms()).is_dropped() {
                        continue;
                    }
                    let before = structure_budget::mark(member);
                    structure_budget::spend(member, Recorded::Member);
                    let (instances, listing) = instances_of(attribute, member).map_err(at)?;
                    if listing == Listing::Single && !written.unarrayed.contains(&attribute_name) {
                        written.unarrayed.push(attribute_name.clone()); // clone: the list takes its own copy of the name, since the attribute map takes the original.
                    }
                    if before.is_some() {
                        costs.insert(attribute_name.clone(), structure_budget::spent_since(member, before)); // clone: the cost map takes its own copy of the name, since the attribute map takes the original.
                    }
                    written.attrs.insert(attribute_name, instances);
                }
            }
        }
        Ok(written)
    }

    /// Whether the body writes any attribute (clause 5.6.11.4: "the
    /// remaining input data"), one held as written included.
    #[must_use]
    pub fn has_attributes(&self) -> bool {
        !self.attrs.is_empty() || self.held_attribute_keys().next().is_some()
    }

    /// The terms of the attributes the body holds as written, each a term
    /// that redefines the core term it stands for, which need not be spelled as
    /// an attribute name.
    pub fn held_attribute_keys(&self) -> impl Iterator<Item = &DefinedTerm> {
        self.redefined.iter().filter(|member| is_held_attribute(member)).map(RedefinedMember::key)
    }

    /// Take the named attributes out of the body, by the key each is written
    /// under: `attributes` among those read, `held` among those held as
    /// written. Reports what is left.
    pub fn strip_attributes(&mut self, attributes: &[AttributeName], held: &[DefinedTerm]) -> AttributeStrip {
        let before = self.attrs.len() + self.held_attribute_keys().count();
        for attribute in attributes {
            self.attrs.shift_remove(attribute.as_str());
        }
        self.unarrayed.retain(|written| !attributes.contains(written));
        self.redefined.retain(|member| !is_held_attribute(member) || !held.contains(member.key()));
        AttributeStrip::from_counts(before, self.attrs.len() + self.held_attribute_keys().count())
    }

    /// Screen the body for the keys and the nulls clause 4.6.4 forbids: the
    /// ones JSON-LD expansion would drop or rewrite past recovery, each key
    /// read through `terms`, in the order the compact JSON states them. Read
    /// off the decoded instances, never off a copy of the whole body.
    ///
    /// # Errors
    ///
    /// Returns the first key or null clause 4.6.4 refuses.
    pub fn screen_keys(&self, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
        let mut members: Vec<(&str, &[Attribute])> = self.attrs.iter().map(|(name, instances)| (name.as_str(), instances.as_slice())).collect();
        if let Some(WrittenScope::Reified(instances)) = &self.scope {
            members.push((compact_properties::SCOPE, instances));
        }
        // The rule walks a JSON object, whose members come in name order.
        members.sort_unstable_by_key(|(name, _)| *name);
        members
            .into_iter()
            .filter(|(name, _)| !is_native_json_member(name))
            .try_for_each(|(name, instances)| {
                screen_member_name(name, NameStanding::DocumentTop, terms)?;
                screen_keys_in_instances(instances, &[member_segment(name)], terms)
            })?;
        screen_keys_in_redefined(&self.redefined, &[], terms)
    }

    /// The body as the entity fragment its paths and instances are, and the
    /// reified Scope it dates, if any.
    #[must_use]
    pub fn into_fragment(self) -> (EntityPatch<AttributeValue>, Option<Vec<Attribute>>) {
        let (scope, reified) = match self.scope {
            Some(WrittenScope::Paths(paths)) => (Some(paths), None),
            Some(WrittenScope::Reified(instances)) => (None, Some(instances)),
            None => (None, None),
        };
        let fragment = EntityPatch {
            id: self.id,
            type_: self.type_,
            scope,
            expires_at: self.expires_at,
            location: None,
            observation_space: None,
            operation_space: None,
            attrs: self
                .attrs
                .into_iter()
                .map(|(name, instances)| (name, AttributeValue::Multiple(instances)))
                .collect(),
            redefined: self.redefined,
        };
        (fragment, reified)
    }
}

/// The body as a client would write it normalized: what a Context Source is
/// forwarded.
// Hand-written: the Scope is either a paths member or an instance array, and
// every attribute is the array of its instances; no derive writes either.
impl Serialize for WrittenTemporalEntity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut object = serializer.serialize_map(None)?;
        if let Some(id) = &self.id {
            object.serialize_entry(keyword::ID_ALIAS, id)?;
        }
        if let Some(type_) = &self.type_ {
            object.serialize_entry(keyword::TYPE_ALIAS, type_)?;
        }
        match &self.scope {
            Some(WrittenScope::Paths(paths)) => object.serialize_entry(compact_properties::SCOPE, paths)?,
            Some(WrittenScope::Reified(instances)) => object.serialize_entry(compact_properties::SCOPE, instances)?,
            None => {}
        }
        if let Some(expires_at) = &self.expires_at {
            object.serialize_entry(compact_properties::EXPIRES_AT, &instant_text(*expires_at))?;
        }
        for (name, instances) in &self.attrs {
            object.serialize_entry(name.as_str(), instances)?;
        }
        object.end()
    }
}

// Hand-written: the body is read by the compact model's reading of a node,
// which no derive expresses.
impl<'de> Deserialize<'de> for WrittenTemporalEntity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<WrittenTemporalEntity, D::Error> {
        let literal = JsonLiteral::deserialize(deserializer)?;
        WrittenTemporalEntity::from_node(literal.piece()).map_err(refusal)
    }
}

impl RequestBody for WrittenTemporalEntity {
    /// Each geometry and each growing member is recorded within the bounds.
    /// The evolution document is held to the entity value limit as a whole
    /// (clause 6.3.2), so the same budget bounds the instances it carries.
    const BOUNDING: Bounding<WrittenTemporalEntity> = Bounding::Within(read_bounded_request_node);
    /// A member under a term redefining a core term is held as written, as
    /// an entity's is.
    const HELD_MEMBERS: HeldMembers = HeldMembers::AsWritten;

    /// Decode a Temporal Evolution from the one JSON value of a request body,
    /// read in place as a Context Producer wrote it.
    fn from_request_piece(piece: JsonPiece<'_>, reading: ContextReading<'_>) -> Result<WrittenTemporalEntity, sonic_rs::Error> {
        read_request_node(piece, reading)
    }
}

impl NodeRead for WrittenTemporalEntity {
    fn read_node<'n, N: CompactNode<'n>>(node: N) -> Result<WrittenTemporalEntity, sonic_rs::Error> {
        WrittenTemporalEntity::from_node(ProducedNode::recording_deletions(node)).map_err(refusal)
    }
}

/// The members of the entity itself a Temporal Evolution may write beside its
/// identity; every other member is an attribute.
const ENTITY_MEMBERS: [&str; 5] = [
    compact_properties::CREATED_AT,
    compact_properties::MODIFIED_AT,
    compact_properties::DELETED_AT,
    compact_properties::EXPIRES_AT,
    compact_properties::SCOPE,
];

/// Whether a member held as written is an attribute rather than a member of
/// the entity itself.
fn is_held_attribute(member: &RedefinedMember) -> bool {
    !ENTITY_MEMBERS.contains(&member.core())
}

/// Read a member the node writes: a JSON `null` is no value of any member
/// (clause 5.2.1).
fn optional<'n, T: DeserializeOwned, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<Option<T>, NodeReadError> {
    present_member(node, name).map(Some)
}

/// The Scope a node writes: a history of instances when it is one instance
/// object or a non-empty array of them (clause 4.5.6), the paths of clause
/// 4.18 otherwise.
///
/// An array of instances opens with an object, so its elements are shaped
/// once, to tell instances from paths and to read the instances; an array
/// opening with anything else is read as paths without being shaped.
fn written_scope<'n, N: CompactNode<'n>>(node: N) -> Result<Option<WrittenScope>, NodeReadError> {
    match node.shape() {
        NodeShape::Object(members) if holds_no_value(&members) => {
            let (instances, _) = instances_of_shape(compact_properties::SCOPE, node, NodeShape::Object(members))?;
            Ok(Some(WrittenScope::Reified(instances)))
        }
        NodeShape::Array(items) if items.first().is_some_and(|item| item.node_kind() == NodeKind::Object) => {
            let shaped: Vec<_> = items.into_iter().map(|item| (item, item.shape())).collect();
            if shaped.iter().all(|(_, shape)| is_instance_object(shape)) {
                return Ok(Some(WrittenScope::Reified(listed_items(compact_properties::SCOPE, shaped)?)));
            }
            scope_paths(node)
        }
        NodeShape::Null
        | NodeShape::Boolean(_)
        | NodeShape::Number(_)
        | NodeShape::String(_)
        | NodeShape::Array(_)
        | NodeShape::Object(_)
        | NodeShape::Geometry(_) => scope_paths(node),
    }
}

/// The Scope paths of clause 4.18 a node writes.
fn scope_paths<'n, N: CompactNode<'n>>(node: N) -> Result<Option<WrittenScope>, NodeReadError> {
    let paths = present_member_by(node, RefusedMember::Scope, ScopeMember::from_node)?;
    Ok(Some(WrittenScope::Paths(paths)))
}

/// Whether a node shaped as `shape` is an object standing for a Scope
/// instance.
fn is_instance_object<'n, N: CompactNode<'n>>(shape: &NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> bool {
    match shape {
        NodeShape::Object(members) => holds_no_value(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether the members of an object hold no `@value`. One that does is a
/// value object (JSON-LD 1.1 section 9.5), the form compaction writes a Scope
/// string in under a default language (JSON-LD 1.1 API section 6.3.2), so it
/// is one Scope item, whatever it holds beside, and never an instance.
fn holds_no_value<N: Copy>(members: &NodeMembers<'_, N>) -> bool {
    !members.contains(keyword::VALUE)
}

#[cfg(test)]
mod tests;
