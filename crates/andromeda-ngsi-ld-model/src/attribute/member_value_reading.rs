//! Decoding the value of one member of a compact attribute instance, and
//! locating a member's refusal at it.
//!
//! A JSON `null` is no value of any member (ETSI GS CIM 009 clause 5.2.1), an
//! absent optional member is no value, and an instant member reads by the
//! clause 4.6.3 `DateTime` rules.

use crate::{
    attribute::{instance_node::required, object_list::RelationshipObjectList},
    compact_member::{decoded, decoded_dataset_selector, decoded_identifier},
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use andromeda_ngsi_ld_representation::{compact_node::CompactNode, value_budget::ValueBudget};
use cefact_units::UnitCode;
use chrono::{DateTime, Utc};
use serde::de::{DeserializeOwned, DeserializeSeed};
use serde_json::Error as JsonError;
use std::{marker::PhantomData, str::FromStr};

/// The attribute name an instance is written under.
///
/// # Errors
///
/// Returns [`NodeRefusal::AttributeName`] for a name that is no attribute name.
pub(crate) fn attribute_name(attribute: &str) -> Result<AttributeName, NodeRefusal> {
    AttributeName::from_str(attribute).map_err(NodeRefusal::AttributeName)
}

/// Decode the `unitCode` of an instance of the attribute named `attribute`:
/// absent is no unit, a JSON `null` is no value of any member (clause 5.2.1),
/// and one that is no UN/CEFACT common code refuses the instance (Table
/// 5.2.5-1).
///
/// # Errors
///
/// Returns [`NodeRefusal::Null`] for a `null` member and
/// [`NodeRefusal::UnitCodeUnusable`] for a member that does not decode as a
/// common code.
pub(crate) fn unit_code_member<'n, N: CompactNode<'n>>(attribute: &str, member: Option<N>) -> Result<Option<UnitCode>, NodeReadError> {
    let Some(member) = member else {
        return Ok(None);
    };
    let member = required(member, RefusedMember::UnitCode)?;
    match decoded::<UnitCode, N>(member) {
        Ok(unit_code) => Ok(Some(unit_code)),
        Err(source) => Err(refused_member(
            RefusedMember::UnitCode,
            NodeRefusal::UnitCodeUnusable {
                attribute: attribute_name(attribute)?,
                source,
            },
        )),
    }
}

/// The refusal of the member `member`, located at it.
pub(crate) fn refused_member(member: RefusedMember, refusal: NodeRefusal) -> NodeReadError {
    NodeReadError::from(refusal).within_member(&member.to_string())
}

/// An `objectList` or `previousObjectList`, an entry written as an object
/// read by the core term its member stands for: clause 4.5.22.2 names it
/// `object`, and compaction writes it under the term the context defines for
/// `ngsi-ld:hasObject`. An entry written as a node reference, its target under
/// `id`, `@id` or a term the context aliases to `@id`, is no Relationship
/// object and is refused. Every reader of the member (an instance, a merge
/// fragment) reads it here.
///
/// # Errors
///
/// Returns [`NodeRefusal::Member`] when the member is no list of Relationship
/// objects.
pub(crate) fn object_list<'n, N: CompactNode<'n>>(node: N, name: RefusedMember) -> Result<RelationshipObjectList, NodeReadError> {
    node.decoded_through_terms(RelationshipObjectList::within(node.value_budget()))
        .map_err(|source| refused_member(name, NodeRefusal::Member { member: name, source }))
}

/// Decode a member that is present as a `T`, the refusal left for the caller
/// to locate: a JSON `null` is no value of any member (clause 5.2.1).
///
/// # Errors
///
/// Returns [`NodeRefusal::Null`] for a `null` member and
/// [`NodeRefusal::Member`] when the member does not decode as a `T`.
pub(crate) fn present_member<'n, T: DeserializeOwned, N: CompactNode<'n>>(member: N, name: RefusedMember) -> Result<T, NodeReadError> {
    present_member_within(member, name, |_| PhantomData::<T>)
}

/// Decode a member that is present by the seed `seed_for` builds from the
/// budget of values the member's entity may still hold, the refusal left for
/// the caller to locate: a JSON `null` is no value of any member (clause
/// 5.2.1).
///
/// # Errors
///
/// As [`present_member`].
pub(crate) fn present_member_within<'n, T, S, N>(
    member: N,
    name: RefusedMember,
    seed_for: impl FnOnce(Option<&'n ValueBudget>) -> S,
) -> Result<T, NodeReadError>
where
    S: for<'de> DeserializeSeed<'de, Value = T>,
    N: CompactNode<'n>,
{
    present_member_by(member, name, |member| member.decoded_by(seed_for(member.value_budget())))
}

/// Decode a member that is present by `decode`, the refusal left for the
/// caller to locate: a JSON `null` is no value of any member (clause 5.2.1).
///
/// # Errors
///
/// As [`present_member`].
pub(crate) fn present_member_by<'n, T, N: CompactNode<'n>>(
    member: N,
    name: RefusedMember,
    decode: impl FnOnce(N) -> Result<T, JsonError>,
) -> Result<T, NodeReadError> {
    if member.is_null() {
        return Err(NodeRefusal::Null.into());
    }
    decode(member).map_err(|source| NodeRefusal::Member { member: name, source }.into())
}

/// Decode an optional member by `decode`, located at it: absent is no value.
///
/// # Errors
///
/// As [`present_member`].
pub(crate) fn optional_member_by<'n, T, N: CompactNode<'n>>(
    member: Option<N>,
    name: RefusedMember,
    decode: impl FnOnce(N) -> Result<T, JsonError>,
) -> Result<Option<T>, NodeReadError> {
    member
        .map(|member| present_member_by(member, name, decode).map_err(|error| error.within_member(&name.to_string())))
        .transpose()
}

/// Decode an optional member by the seed `seed_for` builds from the budget of
/// values the member's entity may still hold, located at it: absent is no
/// value.
///
/// # Errors
///
/// As [`present_member`].
pub(crate) fn optional_member_within<'n, T, S, N>(
    member: Option<N>,
    name: RefusedMember,
    seed_for: impl FnOnce(Option<&'n ValueBudget>) -> S,
) -> Result<Option<T>, NodeReadError>
where
    S: for<'de> DeserializeSeed<'de, Value = T>,
    N: CompactNode<'n>,
{
    optional_member_by(member, name, |member| member.decoded_by(seed_for(member.value_budget())))
}

/// Decode an optional member, located at it: absent is no value.
///
/// # Errors
///
/// As [`present_member`].
pub(crate) fn optional_member<'n, T: DeserializeOwned, N: CompactNode<'n>>(member: Option<N>, name: RefusedMember) -> Result<Option<T>, NodeReadError> {
    optional_member_by(member, name, decoded)
}

/// Read an optional instant member (`observedAt`, `expiresAt`, a system
/// time) by the clause 4.6.3 `DateTime` rules.
///
/// # Errors
///
/// Returns [`NodeRefusal::Member`] when the member is not a clause 4.6.3
/// `DateTime`.
pub(crate) fn optional_instant_member<'n, N: CompactNode<'n>>(member: Option<N>, name: RefusedMember) -> Result<Option<DateTime<Utc>>, NodeReadError> {
    Ok(optional_member::<NgsiLdDateTime, N>(member, name)?.map(NgsiLdDateTime::get))
}

/// Read the optional `datasetId` of an instance (clause 4.5.5).
///
/// "If no datasetId is provided, or "datasetId": "@none" is supplied, it is
/// considered as the default Attribute instance", so the keyword reads as no
/// `datasetId` at all and the instance is the one an absent member makes.
///
/// # Errors
///
/// Returns [`NodeRefusal::Member`] when the member is neither the `@none`
/// keyword nor a URI.
pub(crate) fn optional_dataset_member<'n, N: CompactNode<'n>>(member: Option<N>) -> Result<Option<Identifier>, NodeReadError> {
    Ok(optional_member_by(member, RefusedMember::DatasetId, decoded_dataset_selector)?.and_then(DatasetSelector::into_named))
}

/// Read the optional `instanceId` of an instance (clause 4.5.7).
///
/// # Errors
///
/// Returns [`NodeRefusal::Member`] when the member is no identifier.
pub(crate) fn optional_instance_id_member<'n, N: CompactNode<'n>>(member: Option<N>) -> Result<Option<Identifier>, NodeReadError> {
    optional_member_by(member, RefusedMember::InstanceId, decoded_identifier)
}
