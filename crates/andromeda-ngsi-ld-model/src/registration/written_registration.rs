//! Reading a Context Source Registration as it was written, in one pass.
//!
//! Clause 4.9 lets a registration carry Context Source Properties beyond the
//! members Table 5.2.9-1 defines, and the broker carries each as data, every
//! number as written. The registration's derived reading buffers every member
//! its flattened groups read, and the buffer holds a number as the
//! deserializer interprets it: a number past a double rounded, `1e400`
//! refused, `-0` without its sign. So the members are sorted as they are read:
//! a Context Source Property is read as the JSON literal it was written as, a
//! geometry is read straight from the deserializer, every coordinate as
//! written, and only the other defined members reach the derived reading.

use crate::registration::ContextSourceRegistration;
use andromeda_json_literal::{JsonLiteral, piece::JsonString};
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, reference::NgsiLdReferenceError};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use indexmap::{IndexMap, map::Entry};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{
        DeserializeSeed,
        Error as DeserializeError,
        MapAccess,
        Visitor,
        value::{BorrowedStrDeserializer, MapAccessDeserializer, StringDeserializer},
    },
};
use std::{borrow::Cow, fmt};
use strum::{Display, EnumString};
use thiserror::Error;

/// The members Table 5.2.9-1 of clause 5.2.9 defines for a Context Source
/// Registration that the derived reading reads, as they are spelled on the
/// wire: every defined member but the geometries.
const DERIVED_MEMBERS: [&str; 26] = [
    keyword::ID_ALIAS,
    keyword::TYPE_ALIAS,
    compact_properties::REGISTRATION_NAME,
    compact_properties::DESCRIPTION,
    compact_properties::TENANT,
    compact_properties::INFORMATION,
    compact_properties::DATASET_ID,
    compact_properties::SCOPE,
    compact_properties::OBSERVATION_INTERVAL,
    compact_properties::MANAGEMENT_INTERVAL,
    compact_properties::ENDPOINT,
    compact_properties::ACCEPT,
    compact_properties::MODE,
    compact_properties::OPERATIONS,
    compact_properties::REFRESH_RATE,
    compact_properties::MANAGEMENT,
    compact_properties::CONTEXT_SOURCE_INFO,
    compact_properties::CONTEXT_SOURCE_ALIAS,
    compact_properties::STATUS,
    compact_properties::TIMES_SENT,
    compact_properties::TIMES_FAILED,
    compact_properties::LAST_SUCCESS,
    compact_properties::LAST_FAILURE,
    compact_properties::EXPIRES_AT,
    compact_properties::CREATED_AT,
    compact_properties::MODIFIED_AT,
];

/// A geometry member of a registration (clause 5.2.9), read straight from
/// the deserializer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString)]
#[strum(serialize_all = "camelCase")]
enum GeometryMember {
    /// `location`.
    Location,
    /// `observationSpace`.
    ObservationSpace,
    /// `operationSpace`.
    OperationSpace,
}

/// A registration document that cannot be read.
#[derive(Debug, Error)]
enum WrittenRegistrationError {
    /// A member the specification does not define is named by no attribute
    /// name.
    #[error("a member of the registration is named by no attribute name: {0}")]
    PropertyName(#[source] NgsiLdReferenceError),
    /// A Context Source Property is written twice.
    #[error("the member {0} is written twice")]
    RepeatedProperty(AttributeName),
    /// A geometry member is written twice.
    #[error("the member {0} is written twice")]
    RepeatedGeometry(GeometryMember),
}

/// The members read beside the derived reading.
#[derive(Default)]
struct SetAside {
    /// The `location` written.
    location: Option<Geometry>,
    /// The `observationSpace` written.
    observation_space: Option<Geometry>,
    /// The `operationSpace` written.
    operation_space: Option<Geometry>,
    /// The Context Source Properties, in the order written.
    properties: IndexMap<AttributeName, JsonLiteral>,
}

impl SetAside {
    /// The slot of `member`.
    const fn geometry(&mut self, member: GeometryMember) -> &mut Option<Geometry> {
        match member {
            GeometryMember::Location => &mut self.location,
            GeometryMember::ObservationSpace => &mut self.observation_space,
            GeometryMember::OperationSpace => &mut self.operation_space,
        }
    }

    /// `registration` with the members set aside put in place.
    fn placed_in(self, mut registration: ContextSourceRegistration) -> ContextSourceRegistration {
        registration.coverage.location = self.location;
        registration.coverage.observation_space = self.observation_space;
        registration.coverage.operation_space = self.operation_space;
        registration.additional_properties = self.properties;
        registration
    }
}

// Hand-written: the derive is made inherent by `remote = "Self"` so the
// reading below can run it over the members it reads; writing is the derived
// writing unchanged.
impl Serialize for ContextSourceRegistration {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ContextSourceRegistration::serialize(self, serializer)
    }
}

// Hand-written: the members are sorted as they are read, which no derive
// expresses.
impl<'de> Deserialize<'de> for ContextSourceRegistration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ContextSourceRegistration, D::Error> {
        deserializer.deserialize_map(RegistrationVisitor)
    }
}

/// Reads a registration's members, sorting them as they come.
struct RegistrationVisitor;

impl<'de> Visitor<'de> for RegistrationVisitor {
    type Value = ContextSourceRegistration;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a context source registration")
    }

    fn visit_map<A: MapAccess<'de>>(self, members: A) -> Result<ContextSourceRegistration, A::Error> {
        let mut set_aside = SetAside::default();
        // The derived reading, which `remote = "Self"` makes an inherent
        // function instead of the `Deserialize` implementation above.
        let registration = ContextSourceRegistration::deserialize(MapAccessDeserializer::new(DerivedMembers {
            members,
            set_aside: &mut set_aside,
        }))?;
        Ok(set_aside.placed_in(registration))
    }
}

/// The members of a registration the derived reading reads; every other
/// member is read into `set_aside` on the way.
struct DerivedMembers<'s, A> {
    /// The registration's members as written.
    members: A,
    /// Where the members not handed on are read into.
    set_aside: &'s mut SetAside,
}

impl<'de, A: MapAccess<'de>> DerivedMembers<'_, A> {
    /// Read the value of the member `name`, which the derived reading does
    /// not read, into its place.
    fn read_aside(&mut self, name: &str) -> Result<(), A::Error> {
        if let Ok(member) = name.parse::<GeometryMember>() {
            let geometry = self.members.next_value::<Option<Geometry>>()?;
            let slot = self.set_aside.geometry(member);
            if slot.is_some() {
                return Err(A::Error::custom(WrittenRegistrationError::RepeatedGeometry(member)));
            }
            *slot = geometry;
            return Ok(());
        }
        let property = name
            .parse::<AttributeName>()
            .map_err(|source| A::Error::custom(WrittenRegistrationError::PropertyName(source)))?;
        let literal = self.members.next_value::<JsonLiteral>()?;
        match self.set_aside.properties.entry(property) {
            Entry::Vacant(vacant) => {
                vacant.insert(literal);
                Ok(())
            }
            Entry::Occupied(occupied) => Err(A::Error::custom(WrittenRegistrationError::RepeatedProperty(occupied.key().clone()))),
        }
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for DerivedMembers<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        loop {
            let Some(JsonString(name)) = self.members.next_key::<JsonString<'de>>()? else {
                return Ok(None);
            };
            if DERIVED_MEMBERS.contains(&name.as_ref()) {
                return match name {
                    Cow::Borrowed(name) => seed.deserialize(BorrowedStrDeserializer::new(name)).map(Some),
                    Cow::Owned(name) => seed.deserialize(StringDeserializer::new(name)).map(Some),
                };
            }
            self.read_aside(&name)?;
        }
    }

    fn next_value_seed<S: DeserializeSeed<'de>>(&mut self, seed: S) -> Result<S::Value, A::Error> {
        self.members.next_value_seed(seed)
    }
}
