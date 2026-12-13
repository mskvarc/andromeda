//! Reading a whole [`Entity`], or the partial [`EntityPatch`], from a compact
//! node (ETSI GS CIM 009 clause 5.2.4).
//!
//! Each member is placed by the name it is written under
//! ([`EntityMember::named`]), decoded by the type the entity holds it in, and
//! each attribute member is read by [`MemberReading::from_node`], or by
//! [`MemberReading::from_fragment_node`] where every attribute is a bare
//! Attribute Fragment. A refusal is located from the top of the entity. A
//! member written under a term that redefines its core term is held as written
//! for the JSON-LD processor instead, an attribute so held made ready for it
//! with each geometry written as a JSON string in it held as the object it
//! encodes, and an attribute whose name the context maps to null is left
//! unread, as expansion drops it (clause 5.5.7), whether the entity is a
//! document or an inline entity of a Relationship.

use crate::{
    attribute::{
        held_attribute::hold_attribute_under,
        member_reading::MemberReading,
        member_value_reading::{optional_instant_member, present_member_by},
        structure_budget::{self, Recorded},
    },
    compact_member::{decoded_entity_type, decoded_identifier},
    entity::{Entity, EntityPatch},
    entity_member::{EntityForm, EntityMember, SharedMembers},
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    redefined_reading::hold_under,
    scope_member::ScopeMember,
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_representation::{
    compact_key_admission::member_name::{NameStanding, member_name_reading},
    compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName},
    redefined_members::RedefinedMembers,
    redefining_term::RedefiningTerm,
    value_budget::Spent,
};
use andromeda_ngsi_ld_vocabulary::keyword;
use foldhash::fast::RandomState;
use sonic_rs::Error as JsonError;
use std::collections::HashMap;

impl<M: MemberReading> Entity<M> {
    /// The entity a compact node is.
    ///
    /// # Errors
    ///
    /// Returns [`NodeReadError::Refused`] for a node that is no entity: no
    /// object, an entity member that does not decode, an attribute named by no
    /// attribute name or refused as an attribute, or a missing `id` or `type`.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<Entity<M>, NodeReadError> {
        shared_members(node, EntityForm::Entity, AttributeReading::Member)?
            .into_entity()
            .map_err(|missing| NodeRefusal::Missing { member: missing.member() }.into())
    }
}

impl<M: MemberReading> EntityPatch<M> {
    /// The partial entity a compact node is.
    ///
    /// # Errors
    ///
    /// As [`Entity::from_node`], except that no member is required.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<EntityPatch<M>, NodeReadError> {
        shared_members(node, EntityForm::Patch, AttributeReading::Member).map(SharedMembers::into_patch)
    }

    /// The partial entity a compact node is when every attribute it holds is
    /// the bare Attribute Fragment of clauses 5.6.4 and 5.6.19: an object is
    /// the instance it updates even when it names neither a `type` nor a value
    /// member.
    ///
    /// # Errors
    ///
    /// As [`EntityPatch::from_node`].
    pub fn from_fragment_node<'n, N: CompactNode<'n>>(node: N) -> Result<EntityPatch<M>, NodeReadError> {
        shared_members(node, EntityForm::Patch, AttributeReading::Fragment).map(SharedMembers::into_patch)
    }
}

/// How an attribute member of an entity node is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttributeReading {
    /// As a member written where an attribute stands.
    Member,
    /// As the bare Attribute Fragment a request path names the attribute of.
    Fragment,
}

impl AttributeReading {
    /// The member `node`, written for the attribute `name`, is.
    fn read<'n, M: MemberReading, N: CompactNode<'n>>(self, name: &str, node: N) -> Result<M, NodeReadError> {
        match self {
            AttributeReading::Member => M::from_node(name, node),
            AttributeReading::Fragment => M::from_fragment_node(name, node),
        }
    }
}

/// Read every member of an entity node as `form` names them, each as the walk
/// of the node hands it over, so the members skipped past the structure
/// budget are never held.
fn shared_members<'n, M: MemberReading, N: CompactNode<'n>>(node: N, form: EntityForm, reading: AttributeReading) -> Result<SharedMembers<M>, NodeReadError> {
    let NodeShape::Object(members) = node.walk() else {
        return Err(NodeRefusal::NotAnObject.into());
    };
    let mut read = SharedMembers::default();
    let mut costs: HashMap<AttributeName, Spent, RandomState> = HashMap::default();
    for (name, member) in members {
        // Clause 6.3.5: the `@context` of an `application/ld+json` document is
        // the document's, not a member of the entity it holds.
        if name == keyword::CONTEXT {
            continue;
        }
        let at = |error: NodeReadError| error.within_member(&name);
        if let Some(term) = name.redefining_term() {
            hold_entity_member(&mut read.redefined, &name, form, term, member)?;
            continue;
        }
        match EntityMember::named(&name, form).map_err(|source| at(NodeRefusal::AttributeName(source).into()))? {
            EntityMember::Id => read.id = identity(member, form, RefusedMember::Id, decoded_identifier).map_err(at)?,
            EntityMember::Type => read.type_ = identity(member, form, RefusedMember::Type, decoded_entity_type).map_err(at)?,
            EntityMember::Scope => read.scope = present_member_by(member, RefusedMember::Scope, ScopeMember::from_node).map(Some).map_err(at)?,
            EntityMember::ExpiresAt => read.expires_at = optional_instant_member(Some(member), RefusedMember::ExpiresAt).map_err(at)?,
            EntityMember::CreatedAt => read.created_at = optional_instant_member(Some(member), RefusedMember::CreatedAt).map_err(at)?,
            EntityMember::ModifiedAt => read.modified_at = optional_instant_member(Some(member), RefusedMember::ModifiedAt).map_err(at)?,
            EntityMember::DeletedAt => read.deleted_at = optional_instant_member(Some(member), RefusedMember::DeletedAt).map_err(at)?,
            EntityMember::Location => read.location = optional_attribute(&name, member, reading).map_err(at)?,
            EntityMember::ObservationSpace => read.observation_space = optional_attribute(&name, member, reading).map_err(at)?,
            EntityMember::OperationSpace => read.operation_space = optional_attribute(&name, member, reading).map_err(at)?,
            EntityMember::Attribute(attribute) => {
                if member_name_reading(name.as_str(), NameStanding::DocumentTop, member.key_terms()).is_dropped() {
                    continue;
                }
                // The member a later one of the same name replaces is dropped
                // and gives back what it was recorded for before the later one
                // is read, so the budget holds what the entity holds.
                if read.attrs.shift_remove(&attribute).is_some() {
                    structure_budget::refund(member, costs.remove(&attribute).unwrap_or_default());
                }
                if structure_budget::is_spent(member) {
                    continue;
                }
                let before = structure_budget::mark(member);
                structure_budget::spend(member, Recorded::Member);
                let value = reading.read(&name, member).map_err(at)?;
                if before.is_some() {
                    costs.insert(attribute.clone(), structure_budget::spent_since(member, before)); // clone: the cost map takes its own copy of the name, since the attribute map takes the original.
                }
                read.attrs.insert(attribute, value);
            }
        }
    }
    Ok(read)
}

/// Hold `member`, the member `name` of an entity in `form` written under
/// `term`, in `held`: an attribute as its held-attribute preparation takes it,
/// any other member as written.
///
/// # Errors
///
/// Returns the refusal of the held member.
#[cold]
fn hold_entity_member<'n, N: CompactNode<'n>>(
    held: &mut RedefinedMembers,
    name: &CompactMemberName<'n>,
    form: EntityForm,
    term: &RedefiningTerm,
    member: N,
) -> Result<(), NodeReadError> {
    match EntityMember::named(name, form) {
        Ok(EntityMember::Location | EntityMember::ObservationSpace | EntityMember::OperationSpace | EntityMember::Attribute(_)) => {
            hold_attribute_under(held, term, member)
        }
        Ok(
            EntityMember::Id
            | EntityMember::Type
            | EntityMember::Scope
            | EntityMember::ExpiresAt
            | EntityMember::CreatedAt
            | EntityMember::ModifiedAt
            | EntityMember::DeletedAt,
        )
        | Err(_) => hold_under(held, term, member),
    }
}

/// Decode the `id` or `type` of an entity by `decode`: required in the whole
/// entity; in a patch optional, where a JSON `null` is no value of any member
/// (clause 5.2.1).
fn identity<'n, T, N: CompactNode<'n>>(
    node: N,
    form: EntityForm,
    name: RefusedMember,
    decode: impl FnOnce(N) -> Result<T, JsonError>,
) -> Result<Option<T>, NodeReadError> {
    match form {
        EntityForm::Entity => decode(node).map(Some).map_err(|source| NodeRefusal::Member { member: name, source }.into()),
        EntityForm::Patch => present_member_by(node, name, decode).map(Some),
    }
}

/// Read one of the clause 5.2.4 geo-property members, which the node writes:
/// a JSON `null` is no value of any member (clause 5.2.1).
fn optional_attribute<'n, M: MemberReading, N: CompactNode<'n>>(name: &str, node: N, reading: AttributeReading) -> Result<Option<M>, NodeReadError> {
    if node.is_null() {
        return Err(NodeRefusal::Null.into());
    }
    reading.read(name, node).map(Some)
}
