//! A member of a merge fragment that either sets a value or removes the one
//! held (ETSI GS CIM 009 clause 5.5.12).
//!
//! Clause 5.5.12 merges a fragment "up to an arbitrary depth", and "NGSI-LD
//! Nulls within the Fragment [...] indicate the removal of existing values
//! within the target member value". A member of a merge fragment is therefore
//! one of two things: the value it sets, or the NGSI-LD Null that removes the
//! value held.

use crate::{
    attribute::member_value_reading::optional_member,
    node_refusal::{NodeReadError, RefusedMember},
};
use andromeda_ngsi_ld_lexicon::time::date_time::NgsiLdDateTime;
use andromeda_ngsi_ld_representation::{compact_node::CompactNode, string_literal::is_null_string};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use chrono::{DateTime, Utc};
use serde::{Serialize, Serializer, de::DeserializeOwned};

/// A merge fragment member: a value to set, or the removal of the one held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patched<T> {
    /// The value the member sets.
    Set(T),
    /// The NGSI-LD Null: the value held is removed.
    Null,
}

impl<T> Patched<T> {
    /// The member with the value it sets mapped through `set`; a removal stays one.
    pub fn map<U>(&self, set: impl FnOnce(&T) -> U) -> Patched<U> {
        match self {
            Patched::Set(value) => Patched::Set(set(value)),
            Patched::Null => Patched::Null,
        }
    }
}

// Hand-written: the removal is written as the NGSI-LD Null string, which no
// derive of an enum expresses beside the untagged value.
impl<T: Serialize> Serialize for Patched<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Patched::Set(value) => value.serialize(serializer),
            Patched::Null => serializer.serialize_str(NULL_URI.as_str()),
        }
    }
}

/// Read an optional member of a merge fragment: absent is no member, the
/// NGSI-LD Null, bare or as a value object, is a removal, a JSON `null` no
/// value of any member (clause 5.2.1), anything else the `T` it decodes as.
///
/// # Errors
///
/// Returns the refusal of a JSON `null` and of a member that does not decode
/// as a `T`, located at the member.
pub(crate) fn patched_member<'n, T: DeserializeOwned, N: CompactNode<'n>>(member: Option<N>, name: RefusedMember) -> Result<Option<Patched<T>>, NodeReadError> {
    match member {
        Some(node) if is_null_string(node) => Ok(Some(Patched::Null)),
        Some(_) | None => Ok(optional_member(member, name)?.map(Patched::Set)),
    }
}

/// Read a merge fragment instant member (`observedAt`, `expiresAt`),
/// accepting the clause 4.6.3 comma separator.
///
/// # Errors
///
/// Returns the refusal of a member that is not an RFC 3339 date-time, located
/// at the member.
pub(crate) fn patched_instant_member<'n, N: CompactNode<'n>>(member: Option<N>, name: RefusedMember) -> Result<Option<Patched<DateTime<Utc>>>, NodeReadError> {
    Ok(patched_member::<NgsiLdDateTime, N>(member, name)?.map(|patched| match patched {
        Patched::Set(instant) => Patched::Set(instant.get()),
        Patched::Null => Patched::Null,
    }))
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::patched::{Patched, patched_member},
        node_refusal::{NodeReadError, RefusedMember},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use serde_json::value::RawValue;

    /// A merge fragment's `unitCode` written as `text`, read as a string.
    fn unit_code(text: Option<&str>) -> Result<Option<Patched<String>>, NodeReadError> {
        let written = text.map(|text| RawValue::from_string(text.to_owned()).expect("the fixture is JSON"));
        patched_member(written.as_deref().map(JsonPiece::new), RefusedMember::UnitCode)
    }

    /// Clauses 5.2.1 and 5.5.12: the NGSI-LD Null removes the member, and a
    /// JSON `null` is no value of any member.
    #[test]
    fn a_merge_member_is_absent_a_removal_a_value_or_refused_for_a_json_null() {
        pretty_assertions::assert_eq!(unit_code(None).expect("absent is read"), None);
        pretty_assertions::assert_eq!(unit_code(Some(r#""urn:ngsi-ld:null""#)).expect("the Null is read"), Some(Patched::Null));
        pretty_assertions::assert_eq!(unit_code(Some(r#""CEL""#)).expect("a value is read"), Some(Patched::Set("CEL".to_owned())));
        assert!(unit_code(Some("null")).is_err());
    }

    #[test]
    fn a_removal_is_written_as_the_ngsi_ld_null() {
        pretty_assertions::assert_eq!(serde_json::to_string(&Patched::<u8>::Null).expect("written"), r#""urn:ngsi-ld:null""#);
        pretty_assertions::assert_eq!(serde_json::to_string(&Patched::Set(7_u8)).expect("written"), "7");
    }
}
