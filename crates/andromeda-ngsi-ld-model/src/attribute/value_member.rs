//! The value member of an attribute instance as the typed read leaves it.
//!
//! A family's value member (a Property's `value`, a Relationship's `object`,
//! and so on) is decoded into the type the family holds it in, unless it was
//! written under a term that redefines its core term, or is a typed member
//! (an `objectList`, a geometry) holding a member written under one. Clause
//! 5.5.7 then gives it the meaning JSON-LD 1.1 expansion makes of it under the
//! terms it was written with, which no typed reading of the core member
//! decides: the instance's redefined members hold it as written for the
//! JSON-LD processor, and the value member says so.

use serde::Serialize;

/// A family's value member: decoded, or held as written by the instance's
/// redefined members.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ValueMember<T> {
    /// The value, decoded.
    Read(T),
    /// The member is held as written by the instance's redefined members, for
    /// the JSON-LD processor to expand.
    Redefined,
}

impl<T> ValueMember<T> {
    /// The decoded value, unless the member is held as written.
    #[must_use]
    pub const fn read(&self) -> Option<&T> {
        match self {
            ValueMember::Read(value) => Some(value),
            ValueMember::Redefined => None,
        }
    }

    /// The decoded value for mutation, unless the member is held as written.
    pub const fn read_mut(&mut self) -> Option<&mut T> {
        match self {
            ValueMember::Read(value) => Some(value),
            ValueMember::Redefined => None,
        }
    }

    /// Whether the member is held as written by the instance's redefined
    /// members.
    #[must_use]
    pub const fn is_redefined(&self) -> bool {
        matches!(self, ValueMember::Redefined)
    }
}

#[cfg(test)]
mod tests {
    use crate::attribute::value_member::ValueMember;

    #[test]
    fn a_read_member_gives_its_value_and_a_redefined_one_none() {
        let read = ValueMember::Read(5);
        pretty_assertions::assert_eq!((read.read(), read.is_redefined()), (Some(&5), false));
        let redefined = ValueMember::<i32>::Redefined;
        pretty_assertions::assert_eq!((redefined.read(), redefined.is_redefined()), (None, true));
    }
}
