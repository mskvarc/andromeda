//! Reading a [`RegistrationBody`] member by member from the JSON it arrived as.
//!
//! The members of Table 5.2.9-1 are read into the types that own their
//! restrictions, the three geometries as typed members of the document whose
//! objects hold core terms of their own (clause 4.7), through the typed-member
//! reading of the body's @context as a `GeoProperty` geometry is read; the
//! read-only members of Table 5.2.9-2 are read and set aside,
//! and every other member becomes a Context Source Property held as data
//! (clause 4.9). A Context Source Property is captured as JSON of its own, so
//! the JSON `null` the body reader refuses everywhere else is refused here.
//! The reading is written by hand rather than derived because the catch-all a
//! derive offers (`#[serde(flatten)]`) buffers the whole body, geometries
//! included, before reading any of it.

use crate::{
    csr_member::CsrMember,
    geometry::{RegistrationGeometry, RegistrationGeometrySeed},
    registration_body::RegistrationBody,
};
use andromeda_json_literal::{JsonLiteral, piece::JsonKind};
use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{clearable::Clearable, clearable_array};
use andromeda_ngsi_ld_representation::aliased_deserializer::{geometry_bound_capture::GeometryBoundCapture, typed_member_capture::TypedMemberCapture};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use serde::{
    Deserialize,
    Deserializer,
    de::{Error as DeserializeError, IgnoredAny, MapAccess, Unexpected, Visitor},
};
use std::{fmt, str::FromStr};
use thiserror::Error;

/// A Context Source Property a body names more than once.
#[derive(Debug, Error)]
#[error("the Context Source Property {0} is named twice")]
struct DuplicateProperty(AttributeName);

/// The read-only members of Table 5.2.9-2, which a body may repeat from a
/// retrieved registration and which no client sets.
const READ_ONLY_MEMBERS: [&str; 7] = [
    compact_properties::STATUS,
    compact_properties::TIMES_SENT,
    compact_properties::TIMES_FAILED,
    compact_properties::LAST_SUCCESS,
    compact_properties::LAST_FAILURE,
    compact_properties::CREATED_AT,
    compact_properties::MODIFIED_AT,
];

/// What a member name of the body names.
enum MemberName {
    /// `id`, the identifier the client gives the registration.
    Id,
    /// A member read and set aside.
    Ignored,
    /// A member of Table 5.2.9-1.
    Defined(CsrMember),
    /// A Context Source Property.
    Property(AttributeName),
}

impl<'de> Deserialize<'de> for MemberName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<MemberName, D::Error> {
        deserializer.deserialize_str(MemberNameVisitor)
    }
}

/// Reads one member name.
struct MemberNameVisitor;

impl Visitor<'_> for MemberNameVisitor {
    type Value = MemberName;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a member name")
    }

    fn visit_str<E: DeserializeError>(self, name: &str) -> Result<MemberName, E> {
        if name == keyword::ID_ALIAS {
            return Ok(MemberName::Id);
        }
        if name == keyword::CONTEXT || READ_ONLY_MEMBERS.contains(&name) {
            return Ok(MemberName::Ignored);
        }
        match CsrMember::from_str(name) {
            Ok(member) => Ok(MemberName::Defined(member)),
            Err(_not_defined) => AttributeName::from_str(name).map(MemberName::Property).map_err(E::custom),
        }
    }
}

impl<'de> Deserialize<'de> for RegistrationBody {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RegistrationBody, D::Error> {
        deserializer.deserialize_map(RegistrationBodyVisitor)
    }
}

/// Reads the members of one body.
struct RegistrationBodyVisitor;

impl<'de> Visitor<'de> for RegistrationBodyVisitor {
    type Value = RegistrationBody;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a ContextSourceRegistration object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<RegistrationBody, A::Error> {
        let mut body = RegistrationBody::default();
        while let Some(name) = members.next_key::<MemberName>()? {
            match name {
                MemberName::Id => {
                    if body.id.is_some() {
                        return Err(A::Error::duplicate_field(keyword::ID_ALIAS));
                    }
                    body.id = Some(members.next_value::<Identifier>()?);
                }
                MemberName::Ignored => {
                    members.next_value::<IgnoredAny>()?;
                }
                MemberName::Defined(member) => read_defined(&mut body, member, &mut members)?,
                MemberName::Property(name) => {
                    let value = members.next_value::<JsonLiteral>()?;
                    // Clause 5.2.1: a property admits no null value directly.
                    if value.piece().kind() == JsonKind::Null {
                        return Err(A::Error::invalid_type(Unexpected::Unit, &"a Context Source Property"));
                    }
                    if body.additional_properties.contains_key(&name) {
                        return Err(A::Error::custom(DuplicateProperty(name)));
                    }
                    body.additional_properties.insert(name, value);
                }
            }
        }
        Ok(body)
    }
}

/// Read the value of the member `member` into the slot of `body` that holds it.
fn read_defined<'de, A: MapAccess<'de>>(body: &mut RegistrationBody, member: CsrMember, members: &mut A) -> Result<(), A::Error> {
    match member {
        CsrMember::Type => read(&mut body.type_, member, members),
        CsrMember::Information => read_array(&mut body.information, member, members),
        CsrMember::Mode => read(&mut body.mode, member, members),
        CsrMember::Operations => read_array(&mut body.operations, member, members),
        CsrMember::RegistrationName => read(&mut body.registration_name, member, members),
        CsrMember::Description => read(&mut body.description, member, members),
        CsrMember::DatasetId => read_array(&mut body.dataset_id, member, members),
        CsrMember::Tenant => read(&mut body.tenant, member, members),
        CsrMember::ObservationInterval => read(&mut body.observation_interval, member, members),
        CsrMember::ManagementInterval => read(&mut body.management_interval, member, members),
        CsrMember::Location => read_geometry(&mut body.location, member, members),
        CsrMember::ObservationSpace => read_geometry(&mut body.observation_space, member, members),
        CsrMember::OperationSpace => read_geometry(&mut body.operation_space, member, members),
        CsrMember::ExpiresAt => read(&mut body.expires_at, member, members),
        CsrMember::Endpoint => read(&mut body.endpoint, member, members),
        CsrMember::Accept => read(&mut body.accept, member, members),
        CsrMember::Scope => read_one_or_many(&mut body.scope, member, members),
        CsrMember::RefreshRate => read(&mut body.refresh_rate, member, members),
        CsrMember::Management => read(&mut body.management, member, members),
        CsrMember::ContextSourceInfo => read_array(&mut body.context_source_info, member, members),
        CsrMember::ContextSourceAlias => read(&mut body.context_source_alias, member, members),
    }
}

/// Read the value of `member` into `slot`, which a member written twice would
/// find taken.
fn read<'de, T: Deserialize<'de>, A: MapAccess<'de>>(slot: &mut Clearable<T>, member: CsrMember, members: &mut A) -> Result<(), A::Error> {
    unwritten(slot, member)?;
    *slot = members.next_value()?;
    Ok(())
}

/// Read the value of `member`, a geometry, into `slot`: a typed member whose
/// objects hold core terms of their own (a geometry's `type`), read through
/// the typed-member reading of the body's @context, its `coordinates` recorded
/// within the position limit the body is read within.
fn read_geometry<'de, A: MapAccess<'de>>(slot: &mut Clearable<RegistrationGeometry>, member: CsrMember, members: &mut A) -> Result<(), A::Error> {
    unwritten(slot, member)?;
    *slot = members.next_value_seed(GeometryBoundCapture::new(geometry_member))?;
    Ok(())
}

/// The seed of a geometry member read within `positions`: the NGSI-LD Null or
/// a geometry, read as a typed member.
const fn geometry_member(positions: Option<GeometryPositionLimit>) -> TypedMemberCapture<RegistrationGeometrySeed> {
    TypedMemberCapture::new(RegistrationGeometry::within(positions))
}

/// Read the value of `member`, whose data type is an array, into `slot`: an
/// array holding the NGSI-LD Null alone deletes it as the bare Null does
/// (clause 4.5.0).
fn read_array<'de, E: Deserialize<'de>, A: MapAccess<'de>>(slot: &mut Clearable<Vec<E>>, member: CsrMember, members: &mut A) -> Result<(), A::Error> {
    unwritten(slot, member)?;
    *slot = members.next_value::<ArrayMember<E>>()?.0;
    Ok(())
}

/// Read the value of `member`, whose data type is a string or an array of
/// strings, into `slot`: a single string is the array of that one element.
fn read_one_or_many<'de, E: Deserialize<'de>, A: MapAccess<'de>>(slot: &mut Clearable<Vec<E>>, member: CsrMember, members: &mut A) -> Result<(), A::Error> {
    unwritten(slot, member)?;
    *slot = members.next_value::<OneOrManyMember<E>>()?.0;
    Ok(())
}

/// Refuse a member written twice, whose slot is already taken.
fn unwritten<T, E: DeserializeError>(slot: &Clearable<T>, member: CsrMember) -> Result<(), E> {
    if slot.is_absent() { Ok(()) } else { Err(E::duplicate_field(member.key())) }
}

/// An array member, read by [`clearable_array`].
#[derive(Deserialize)]
#[serde(transparent, bound = "E: Deserialize<'de>")]
struct ArrayMember<E>(#[serde(deserialize_with = "clearable_array::deserialize")] Clearable<Vec<E>>);

/// A member that is one element or an array of them, read by
/// [`clearable_array`].
#[derive(Deserialize)]
#[serde(transparent, bound = "E: Deserialize<'de>")]
struct OneOrManyMember<E>(#[serde(deserialize_with = "clearable_array::deserialize_one_or_many")] Clearable<Vec<E>>);

#[cfg(test)]
mod tests {
    use crate::registration_body::RegistrationBody;
    use andromeda_ngsi_ld_model::clearable::Clearable;

    #[test]
    fn a_member_written_twice_is_refused() {
        let error = sonic_rs::from_str::<RegistrationBody>(r#"{"description": "a", "description": "b"}"#).expect_err("a duplicate member");
        assert!(error.to_string().contains("duplicate field `description`"), "{error}");
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"custom": 1, "custom": 2}"#).is_err());
    }

    #[test]
    fn a_member_that_is_no_name_is_refused() {
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"not a name": 1}"#).is_err());
    }

    #[test]
    fn the_read_only_members_of_a_retrieved_registration_are_set_aside() {
        let body = sonic_rs::from_str::<RegistrationBody>(
            r#"{"status": "ok", "timesSent": 3, "createdAt": "2024-01-01T00:00:00Z", "modifiedAt": "2024-01-02T00:00:00Z", "mode": "redirect"}"#,
        )
        .expect("a retrieved registration is a body");
        assert!(body.additional_properties.is_empty());
        assert!(matches!(body.mode, Clearable::Set(_)));
    }

    /// Clause 5.2.1: a Context Source Property admits no JSON `null`, while a
    /// `null` it holds as data is kept.
    #[test]
    fn a_context_source_property_that_is_a_json_null_is_refused() {
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"custom": null}"#).is_err());
        let body = sonic_rs::from_str::<RegistrationBody>(r#"{"custom": {"a": null}}"#).expect("data holding a null");
        pretty_assertions::assert_eq!(body.additional_properties.len(), 1);
    }

    /// Clause 5.2.9: `scope` is "String or String[]", so a single string is
    /// the one-element list, an invalid string is still refused, and the Null
    /// still deletes it.
    #[test]
    fn a_single_scope_string_is_read_as_a_one_element_list() {
        let single = sonic_rs::from_str::<RegistrationBody>(r#"{"scope": "/FR/Rennes"}"#).expect("a single scope");
        let list = sonic_rs::from_str::<RegistrationBody>(r#"{"scope": ["/FR/Rennes"]}"#).expect("a one-element list");
        pretty_assertions::assert_eq!(single.scope, list.scope);
        assert!(matches!(single.scope, Clearable::Set(ref scopes) if scopes.len() == 1));
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"scope": "not a scope"}"#).is_err());
        assert!(
            sonic_rs::from_str::<RegistrationBody>(r#"{"scope": "urn:ngsi-ld:null"}"#)
                .expect("the Null")
                .scope
                .is_ngsi_ld_null()
        );
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"scope": 5}"#).is_err());
    }

    /// An array member written twice is refused as any member is.
    #[test]
    fn an_array_member_written_twice_is_refused() {
        assert!(sonic_rs::from_str::<RegistrationBody>(r#"{"scope": ["/a"], "scope": "urn:ngsi-ld:null"}"#).is_err());
    }

    #[test]
    fn a_body_that_is_no_object_is_refused() {
        assert!(sonic_rs::from_str::<RegistrationBody>("[]").is_err());
        assert!(sonic_rs::from_str::<RegistrationBody>(r#""registration""#).is_err());
    }
}
