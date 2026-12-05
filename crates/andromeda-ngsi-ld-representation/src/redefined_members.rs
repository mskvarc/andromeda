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
//! node, one word wide; a document written with no redefining term leaves
//! every one empty, with nothing allocated.

use crate::redefining_term::{DefinedTerm, RedefiningTerm};
use andromeda_json_literal::JsonLiteral;
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::iter;

/// The key a held member is written under for the JSON-LD processor.
#[derive(Debug, Clone, PartialEq)]
enum HeldKey {
    /// The term the member was written under, which redefines its core term.
    Term(DefinedTerm),
    /// The core term: the member is a typed member holding a redefined one.
    Core,
}

/// One member held as written.
#[derive(Debug, Clone, PartialEq)]
pub struct RedefinedMember {
    /// The core member it stands in the place of.
    core: &'static str,
    /// The key the member is written under for the JSON-LD processor.
    key: HeldKey,
    /// The member's value, as written or as it was replaced.
    value: JsonLiteral,
}

impl RedefinedMember {
    /// The core member the member stands in the place of.
    #[must_use]
    pub const fn core(&self) -> &'static str {
        self.core
    }

    /// The key the member is written under for the JSON-LD processor: the
    /// term it was written under, or its core term.
    #[must_use]
    pub fn key(&self) -> &str {
        match &self.key {
            HeldKey::Term(term) => term.as_str(),
            HeldKey::Core => self.core,
        }
    }

    /// The member's value, as written or as it was replaced.
    #[must_use]
    pub const fn value(&self) -> &JsonLiteral {
        &self.value
    }

    /// Replace the member's value with `value`, which the JSON-LD processor
    /// then reads under the same key: the value as written once NGSI-LD has
    /// read what JSON-LD does not, such as a concise Linked Entity written
    /// normalized.
    pub fn replace_value(&mut self, value: JsonLiteral) {
        self.value = value;
    }
}

/// The members of one compact node held as written for the JSON-LD
/// processor, in written order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RedefinedMembers(Option<Box<HeldMembers>>);

/// At least one member held, in written order.
#[derive(Debug, Clone, PartialEq)]
struct HeldMembers {
    /// The member held first.
    first: RedefinedMember,
    /// The members held after it.
    rest: Vec<RedefinedMember>,
}

impl RedefinedMembers {
    /// Hold `value`, written under `term`, which redefines the core term it
    /// stands for.
    pub fn hold_under(&mut self, term: &RedefiningTerm, value: JsonLiteral) {
        self.hold(RedefinedMember {
            core: term.core(),
            key: HeldKey::Term(term.term().clone()),
            value,
        });
    }

    /// Hold `value`, the value of the core member `core`, which holds a member
    /// written under a redefining term inside.
    pub fn hold_as_core(&mut self, core: &'static str, value: JsonLiteral) {
        self.hold(RedefinedMember {
            core,
            key: HeldKey::Core,
            value,
        });
    }

    /// Hold `member` after every member held.
    fn hold(&mut self, member: RedefinedMember) {
        match &mut self.0 {
            Some(held) => held.rest.push(member),
            None => {
                self.0 = Some(Box::new(HeldMembers {
                    first: member,
                    rest: Vec::new(),
                }));
            }
        }
    }

    /// Keep only the members `keep` admits, in written order.
    pub fn retain(&mut self, mut keep: impl FnMut(&RedefinedMember) -> bool) {
        let Some(held) = self.0.take() else {
            return;
        };
        let HeldMembers { first, rest } = *held;
        iter::once(first).chain(rest).filter(|member| keep(member)).for_each(|member| self.hold(member));
    }

    /// Whether no member is held.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The members held, in written order.
    pub fn iter(&self) -> impl Iterator<Item = &RedefinedMember> {
        self.0.iter().flat_map(|held| iter::once(&held.first).chain(&held.rest))
    }

    /// The members held, in written order, each open to having its value
    /// replaced.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut RedefinedMember> {
        self.0.iter_mut().flat_map(|held| iter::once(&mut held.first).chain(&mut held.rest))
    }

    /// Write every member held into `map`, each under its key.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn write_into<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        self.iter().try_for_each(|member| map.serialize_entry(member.key(), member.value()))
    }
}

// Hand-written: the keys are the terms the members were written under, which
// a derive cannot name.
impl Serialize for RedefinedMembers {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        self.write_into(&mut map)?;
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        redefined_members::{RedefinedMember, RedefinedMembers},
        redefining_term::RedefiningTerm,
    };
    use andromeda_json_literal::JsonLiteral;
    use std::mem::size_of;

    #[test]
    fn a_member_is_written_under_its_term_and_a_holding_member_under_its_core_term() {
        let mut held = RedefinedMembers::default();
        assert!(held.is_empty());
        held.hold_under(&RedefiningTerm::new("v", "value"), JsonLiteral::admit("[1]").expect("JSON"));
        held.hold_as_core("objectList", JsonLiteral::admit(r#"[{"t":"Building"}]"#).expect("JSON"));
        assert!(!held.is_empty());
        pretty_assertions::assert_eq!(
            held.iter().map(|member| (member.core(), member.key())).collect::<Vec<_>>(),
            vec![("value", "v"), ("objectList", "objectList")]
        );
        pretty_assertions::assert_eq!(
            serde_json::to_string(&held).expect("serializes"),
            r#"{"v":[1],"objectList":[{"t":"Building"}]}"#
        );
    }

    #[test]
    fn retaining_keeps_the_admitted_members_in_written_order() {
        let mut held = RedefinedMembers::default();
        for (term, core) in [("a", "value"), ("b", "object"), ("c", "json")] {
            held.hold_under(&RedefiningTerm::new(term, core), JsonLiteral::admit("1").expect("JSON"));
        }
        held.retain(|member| member.key() != "a");
        pretty_assertions::assert_eq!(held.iter().map(RedefinedMember::key).collect::<Vec<_>>(), ["b", "c"]);
        held.retain(|_| false);
        assert!(held.is_empty());
    }

    #[test]
    fn a_replaced_value_is_written_under_the_key_the_member_is_held_with() {
        let mut held = RedefinedMembers::default();
        for (term, core) in [("a", "entity"), ("b", "value")] {
            held.hold_under(&RedefiningTerm::new(term, core), JsonLiteral::admit("1").expect("JSON"));
        }
        for member in held.iter_mut().filter(|member| member.core() == "entity") {
            member.replace_value(JsonLiteral::admit("2").expect("JSON"));
        }
        pretty_assertions::assert_eq!(serde_json::to_string(&held).expect("serializes"), r#"{"a":2,"b":1}"#);
    }

    #[test]
    fn a_holder_of_no_member_takes_one_word_and_writes_an_empty_object() {
        let held = RedefinedMembers::default();
        pretty_assertions::assert_eq!(size_of::<RedefinedMembers>(), size_of::<usize>());
        pretty_assertions::assert_eq!(held.iter().count(), 0);
        pretty_assertions::assert_eq!(serde_json::to_string(&held).expect("serializes"), "{}");
    }
}
