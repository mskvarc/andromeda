//! Member names borrowed from the value being written.
//!
//! A value held whole while its text is written (the JSON-LD processor's
//! value of an `@json` literal) lends its member names for the whole writing,
//! so they are kept without a copy, as admission keeps the names of a text:
//! a name of a small object is compared with each earlier name of its object,
//! and the names of an object of many members are hashed, so no object costs
//! a comparison of every name with every other.

use crate::canonical_writer::MemberNames;
use andromeda_ngsi_ld_number::json_value::open_member_names::{ObjectNames, OpenMemberNames, Remembered};
use std::borrow::Cow;

/// What is kept of the borrowed member names of one open object.
pub(crate) struct BorrowedObject<'a> {
    /// The names the object's members carried so far.
    names: ObjectNames<'a>,
    /// The name of the member being written; `None` before the first member
    /// is named.
    current: Option<&'a str>,
}

impl<'a> MemberNames for OpenMemberNames<'a> {
    type Name = &'a str;
    type Object = BorrowedObject<'a>;

    fn enter(&mut self) -> BorrowedObject<'a> {
        BorrowedObject {
            names: self.open(),
            current: None,
        }
    }

    fn keep(&mut self, object: &mut BorrowedObject<'a>, name: &'a str) -> Remembered {
        object.current = Some(name);
        self.remember(&mut object.names, Cow::Borrowed(name))
    }

    fn current<'s>(&'s self, object: &'s BorrowedObject<'a>) -> Option<&'s str> {
        object.current
    }

    fn leave(&mut self, object: BorrowedObject<'a>) {
        self.close(object.names);
    }
}
