//! Member names copied into a text of the writer's own.
//!
//! A serialization hands a member name over for the one call that hands it,
//! so the writer copies it, unescaped, after the names of the objects
//! enclosing its object, and drops an object's names when the object closes.
//! A name greater than every earlier name of its object cannot repeat one, so
//! while an object's names ascend each new name is compared with the last
//! alone; once they stop ascending, a new name is compared with every earlier
//! name of its object.

use crate::canonical_writer::{MemberNames, WriteError};
use andromeda_ngsi_ld_number::json_value::open_member_names::Remembered;
use std::ops::Range;

/// The member names, copied, of the objects open around the value being
/// written.
pub(crate) struct CopiedNames {
    /// The names, unescaped, each object's names after those of the object
    /// enclosing it.
    spelled: String,
    /// Where each name of [`CopiedNames::spelled`] stands in it.
    names: Vec<Range<usize>>,
}

/// What is kept of the member names of one open object.
pub(crate) struct CopiedObject {
    /// The index in [`CopiedNames::names`] of the object's first member name.
    first: usize,
    /// Whether every name was greater than the one before it, which makes a
    /// repetition impossible without comparing a new name to more than the
    /// last.
    ascending: bool,
    /// The index in [`CopiedNames::names`] of the name of the member being
    /// written; `None` before the first member is named.
    current: Option<usize>,
}

impl CopiedNames {
    /// Names of no open object.
    pub(crate) const fn new() -> CopiedNames {
        CopiedNames {
            spelled: String::new(),
            names: Vec::new(),
        }
    }

    /// Copy the name `spell` writes unescaped, and tell where it stands in
    /// [`CopiedNames::spelled`].
    pub(super) fn spell(&mut self, spell: impl FnOnce(&mut String) -> Result<(), WriteError>) -> Result<Range<usize>, WriteError> {
        let start = self.spelled.len();
        spell(&mut self.spelled)?;
        Ok(start..self.spelled.len())
    }
}

impl MemberNames for CopiedNames {
    type Name = Range<usize>;
    type Object = CopiedObject;

    fn enter(&mut self) -> CopiedObject {
        CopiedObject {
            first: self.names.len(),
            ascending: true,
            current: None,
        }
    }

    fn keep(&mut self, object: &mut CopiedObject, name: Range<usize>) -> Remembered {
        let earlier = self.names.get(object.first..).unwrap_or_default();
        let spelling = self.spelled.get(name.clone()).unwrap_or_default();
        let after_last = earlier
            .last()
            .and_then(|last| self.spelled.get(last.clone()))
            .is_none_or(|last| last < spelling);
        let repeated = !(object.ascending && after_last) && earlier.iter().any(|other| self.spelled.get(other.clone()) == Some(spelling));
        object.ascending &= after_last;
        object.current = Some(self.names.len());
        self.names.push(name);
        if repeated { Remembered::Repeated } else { Remembered::New }
    }

    fn current<'s>(&'s self, object: &'s CopiedObject) -> Option<&'s str> {
        let name = self.names.get(object.current?)?;
        self.spelled.get(name.clone())
    }

    fn leave(&mut self, object: CopiedObject) {
        if let Some(name) = self.names.get(object.first) {
            self.spelled.truncate(name.start);
        }
        self.names.truncate(object.first);
    }
}
