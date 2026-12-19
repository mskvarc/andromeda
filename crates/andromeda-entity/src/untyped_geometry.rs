//! A String written by a fragment naming no `type` onto an attribute the
//! target entity holds as a `GeoProperty` (clauses 5.6.4 and 5.6.17).
//!
//! A Partial Attribute Update or a Merge Entity fragment may write an instance
//! as an object naming no `type`, which the compact reading takes for the
//! Property clause 4.5.2.3 infers from its `value`. The fragment updates an
//! attribute the target already holds, though: clause 5.6.4.4 holds the type
//! of the fragment to the target's only "if present", and the merge patch of
//! clause 5.5.12 keeps every member a fragment leaves out, `type` among them.
//! Written onto a `GeoProperty`, such an instance stays one, and a String
//! `value`, bare or as a value object, is the geometry it encodes (clause
//! 4.7.2), read by the reader every `GeoProperty` value is read with.
//!
//! So each such instance is read against the attributes the target holds
//! before the fragment is admitted, and its geometry's foreign members and
//! `id` are then named by the request `@context` as an object's are. An
//! attribute a merge fragment holds for the JSON-LD processor under a term
//! redefining the core attribute it stands for is read so too, its members
//! read through the request's aliases. A String written onto an attribute of
//! any other family, or onto one the target does not hold, stays the Property
//! String it reads as, and a fragment holding no such instance and no such
//! attribute reads nothing of the target.

use crate::{
    EntityService,
    entity_validation_reason::EntityValidationReason,
    error::EntityError,
    merge_fragment::{MergeFragmentError, held_attribute_family},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{engine::term_lookup::PreparedTermContext, user_context_admission::AdmittedContext};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    attribute::{
        held_attribute::hold_untyped_as_geo_property,
        key_screening::{member_segment, screen_keys_in_redefined},
        merge_instance::MergeInstance,
        merge_key_screening::screen_keys_in_merge_member,
        merge_member::MergeMember,
    },
    entity::EntityPatch,
    node_refusal::RefusedNode,
};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::compact_key_error::CompactKeyError,
    expansion_key_terms::ExpansionKeyTerms,
    merge_representation::MergeRepresentation,
    redefined_members::RedefinedMember,
};
use std::sync::Arc;

impl EntityService {
    /// Read each instance of `members`, each written for the attribute its
    /// name names under `context`, that is an object naming no `type` with a
    /// String `value`, as an instance of the `GeoProperty` the entity `id` of
    /// `target` holds that attribute as: its String read as the geometry it
    /// encodes. A target that does not exist is left for the write to report
    /// as not found.
    ///
    /// # Errors
    ///
    /// Reports [`EntityError::Validation`] for a String that encodes no
    /// geometry clause 4.7.1 admits, or for a member named by no attribute
    /// name, and the errors of reading the target and of expanding a member
    /// name.
    pub async fn read_untyped_geometries<'m>(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        members: impl IntoIterator<Item = (&'m str, &'m mut MergeMember)>,
        context: &AdmittedContext,
    ) -> Result<(), EntityError> {
        let untyped: Vec<_> = members.into_iter().filter(|(_, member)| writes_untyped_text(member)).collect();
        if untyped.is_empty() {
            return Ok(());
        }
        match self.held_attributes(target, id, context).await? {
            Some(held) => held.read_untyped(self, untyped, context.terms().key_terms()).await,
            None => Ok(()),
        }
    }

    /// Read the merge fragment `patch`, written in `representation`, as
    /// [`EntityService::read_untyped_geometries`] reads its attribute members,
    /// and each attribute it holds for the JSON-LD processor under a term
    /// redefining the core attribute it stands for likewise, its members read
    /// under `context`. A simplified fragment is left as it is: Table
    /// 6.5.3.4-1 reads every member of one that names no family as the bare
    /// value of the type the target holds instead.
    ///
    /// # Errors
    ///
    /// As [`EntityService::read_untyped_geometries`].
    pub async fn read_untyped_patch_geometries(
        &self,
        target: &ContextTarget,
        id: &Identifier,
        patch: &mut EntityPatch<MergeMember>,
        representation: MergeRepresentation,
        context: &AdmittedContext,
    ) -> Result<(), EntityError> {
        let writes_untyped = patch.attribute_members().any(|(_, member)| writes_untyped_text(member));
        if representation == MergeRepresentation::Simplified || (!writes_untyped && patch.redefined.is_empty()) {
            return Ok(());
        }
        let Some(held) = self.held_attributes(target, id, context).await? else {
            return Ok(());
        };
        let key_terms = context.terms().key_terms();
        let untyped: Vec<_> = patch.attribute_members_mut().filter(|(_, member)| writes_untyped_text(member)).collect();
        held.read_untyped(self, untyped, key_terms).await?;
        for member in patch.redefined.iter_mut() {
            if held.is_geo_property(self, member.core()).await? {
                read_held_texts_as_geometries(member, context)?;
            }
        }
        screen_keys_in_redefined(&patch.redefined, &[], key_terms).map_err(key_refusal)
    }

    /// The attributes the entity `id` of `target` holds, and the terms of
    /// `context` its attribute names are expanded with; `None` when no such
    /// entity exists.
    async fn held_attributes(&self, target: &ContextTarget, id: &Identifier, context: &AdmittedContext) -> Result<Option<HeldAttributes>, EntityError> {
        Ok(self.states.get(target, id).await?.map(|existing| HeldAttributes {
            existing,
            terms: self.write_admission.engine().prepare_term_context(context),
        }))
    }
}

/// The attributes a target entity holds, looked up by the names a request
/// writes them under.
struct HeldAttributes {
    /// The target entity.
    existing: Arc<EntityState>,
    /// The terms of the request's `@context`.
    terms: PreparedTermContext,
}

impl HeldAttributes {
    /// Read the String each instance of `members` writes naming no `type` as
    /// a geometry where the target holds the attribute it is written for as a
    /// `GeoProperty`.
    async fn read_untyped(&self, service: &EntityService, members: Vec<(&str, &mut MergeMember)>, key_terms: &ExpansionKeyTerms) -> Result<(), EntityError> {
        for (name, member) in members {
            if self.is_geo_property(service, name).await? {
                read_texts_as_geometries(name, member, key_terms)?;
            }
        }
        Ok(())
    }

    /// Whether the target holds the attribute `name` names as a
    /// `GeoProperty`.
    async fn is_geo_property(&self, service: &EntityService, name: &str) -> Result<bool, EntityError> {
        let iri = service.write_admission().engine().expand_term(name, &self.terms).await?;
        Ok(held_attribute_family(&self.existing, iri.as_str()) == Some(AttributeType::GeoProperty))
    }
}

/// Whether an instance of `member` is an object naming no `type` with a
/// String `value`.
fn writes_untyped_text(member: &MergeMember) -> bool {
    member.instances().any(|instance| instance.untyped_text().is_some())
}

/// Read the String every instance of `member`, written for the attribute
/// `name`, writes naming no `type` as the geometry of a `GeoProperty`, and
/// screen the keys of the foreign members it then holds through `key_terms`
/// (clause 4.6.4), which the admission of the fragment read as a String.
fn read_texts_as_geometries(name: &str, member: &mut MergeMember, key_terms: &ExpansionKeyTerms) -> Result<(), EntityError> {
    let attribute = attribute_name(name)?;
    member
        .instances_mut()
        .try_for_each(MergeInstance::read_text_as_geometry)
        .map_err(|refusal| adaptation(attribute, refusal))?;
    screen_keys_in_merge_member(member, &[member_segment(name)], key_terms).map_err(key_refusal)
}

/// The refusal of a key or a null clause 4.6.4 refuses in a geometry a String
/// became.
const fn key_refusal(error: CompactKeyError) -> EntityError {
    EntityError::Validation(EntityValidationReason::MemberKey(error))
}

/// Read the String every instance of the held attribute `member` writes
/// naming no `type` as the geometry of a `GeoProperty`, its members read under
/// `context`.
fn read_held_texts_as_geometries(member: &mut RedefinedMember, context: &AdmittedContext) -> Result<(), EntityError> {
    let attribute = attribute_name(member.core())?;
    hold_untyped_as_geo_property(member, context.terms().reading()).map_err(|refusal| adaptation(attribute, refusal))
}

/// The attribute name `name` is.
fn attribute_name(name: &str) -> Result<AttributeName, EntityError> {
    name.parse()
        .map_err(|source| EntityError::Validation(EntityValidationReason::AttributeMemberName(source)))
}

/// The refusal of a String written onto the `GeoProperty` `attribute` that
/// encodes no geometry.
const fn adaptation(attribute: AttributeName, refusal: RefusedNode) -> EntityError {
    EntityError::Validation(EntityValidationReason::MemberAdaptation(MergeFragmentError::ValueOfAnotherType {
        attribute,
        existing: AttributeType::GeoProperty,
        refusal,
    }))
}
