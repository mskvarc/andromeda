//! The members of one compact node held as written for the JSON-LD processor.
//!
//! A member written under a term that redefines its core term
//! ([`RedefiningTerm`]) means what JSON-LD 1.1 expansion makes of its value
//! under that term, which no typed reading of the core member decides. Nor
//! does a typed member (an `objectList`, a geometry) holding such a member
//! inside. A reader places either in the node it belongs to, as the core
//! member, and holds its value here as written, with the key the processor
//! reads it under: the term it was written with, or the core term for a typed
//! member holding a redefined one. The typed model keeps one such holder per
//! node; a document written with no redefining term leaves every one empty.

use crate::redefining_term::RedefiningTerm;
use andromeda_json_literal::JsonLiteral;
use serde::{Serialize, Serializer, ser::SerializeMap};

/// One member held as written.
#[derive(Debug, Clone, PartialEq)]
pub struct RedefinedMember {
    /// The core member it stands in the place of.
    core: &'static str,
    /// The key the member is written under for the JSON-LD processor.
    key: Box<str>,
    /// The member's value, as written.
    value: JsonLiteral,
}

impl RedefinedMember {
    /// The core member the member stands in the place of.
    #[must_use]
    pub const fn core(&self) -> &'static str {
        self.core
    }

    /// The key the member is written under for the JSON-LD processor.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The member's value, as written.
    #[must_use]
    pub const fn value(&self) -> &JsonLiteral {
        &self.value
    }
}

/// The members of one compact node held as written for the JSON-LD
/// processor, in written order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RedefinedMembers(Vec<RedefinedMember>);

impl RedefinedMembers {
    /// Hold `value`, written under `term`, which redefines the core term it
    /// stands for.
    pub fn hold_under(&mut self, term: &RedefiningTerm, value: JsonLiteral) {
        self.0.push(RedefinedMember {
            core: term.core(),
            key: Box::from(term.term()),
            value,
        });
    }

    /// Hold `value`, the value of the core member `core`, which holds a member
    /// written under a redefining term inside.
    pub fn hold_as_core(&mut self, core: &'static str, value: JsonLiteral) {
        self.0.push(RedefinedMember {
            core,
            key: Box::from(core),
            value,
        });
    }

    /// Whether no member is held.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The members held, in written order.
    pub fn iter(&self) -> impl Iterator<Item = &RedefinedMember> {
        self.0.iter()
    }

    /// Write every member held into `map`, each under its key.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn write_into<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        self.0.iter().try_for_each(|member| map.serialize_entry(member.key(), member.value()))
    }
}

// Hand-written: the keys are the terms the members were written under, which
// a derive cannot name.
impl Serialize for RedefinedMembers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        self.write_into(&mut map)?;
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use crate::{redefined_members::RedefinedMembers, redefining_term::RedefiningTerm};
    use andromeda_json_literal::JsonLiteral;

    #[test]
    fn a_member_is_written_under_its_term_and_a_holding_member_under_its_core_term() {
        let mut held = RedefinedMembers::default();
        assert!(held.is_empty());
        held.hold_under(&RedefiningTerm::new("v", "value"), JsonLiteral::admit("[1]").expect("JSON"));
        held.hold_as_core("objectList", JsonLiteral::admit(r#"[{"t":"Building"}]"#).expect("JSON"));
        pretty_assertions::assert_eq!(
            held.iter().map(|member| (member.core(), member.key())).collect::<Vec<_>>(),
            vec![("value", "v"), ("objectList", "objectList")]
        );
        pretty_assertions::assert_eq!(
            serde_json::to_string(&held).expect("serializes"),
            r#"{"v":[1],"objectList":[{"t":"Building"}]}"#
        );
    }
}
