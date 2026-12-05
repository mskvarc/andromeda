//! Finding, in one pass over a JSON text, every member written under a term
//! redefining a core term.
//!
//! A body decoded straight into a resource has each such member read by the
//! JSON-LD processor before it is decoded ([`held_member`](crate::held_member)),
//! so every member the decoding can meet is found first, at any depth of the
//! text. The value of such a member is not walked: its own members are found
//! in the value it is delivered as once the processor has read it. Nor is a
//! `@context` member, whose keys are term definitions rather than members. A
//! value no JSON literal admits is not taken: the decoding refuses it where it
//! stands.

use crate::{core_term_aliases::CoreTermAliases, held_member::HeldMember};
use andromeda_json_literal::{JsonLiteral, piece::JsonString};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::de::{DeserializeSeed, Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Deserializer as JsonReader, value::RawValue};
use std::fmt;

/// Every member of the JSON text `text` written under a term of `aliases`
/// that redefines a core term, in written order, outside the values of such
/// members.
///
/// # Errors
///
/// Returns the reader's refusal of a text that is not one JSON value.
pub fn held_members(text: &[u8], aliases: &CoreTermAliases) -> Result<Vec<HeldMember>, serde_json::Error> {
    let mut found = Vec::new();
    let mut reader = JsonReader::from_slice(text);
    MemberScan { aliases, found: &mut found }.deserialize(&mut reader)?;
    reader.end()?;
    Ok(found)
}

/// One value of the text, walked for the members it holds.
struct MemberScan<'s> {
    /// The terms the text is read through.
    aliases: &'s CoreTermAliases,
    /// The members found so far.
    found: &'s mut Vec<HeldMember>,
}

impl<'de> DeserializeSeed<'de> for MemberScan<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

/// Implements the `Visitor` methods of a scalar, which holds no member.
macro_rules! scalar_holds_no_member {
    ($($method:ident($value:ty)),+ $(,)?) => {
        $(
            fn $method<E: DeserializeError>(self, _value: $value) -> Result<(), E> {
                Ok(())
            }
        )+
    };
}

impl<'de> Visitor<'de> for MemberScan<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    scalar_holds_no_member!(
        visit_bool(bool),
        visit_i64(i64),
        visit_i128(i128),
        visit_u64(u64),
        visit_u128(u128),
        visit_f64(f64),
        visit_str(&str),
        visit_borrowed_str(&'de str),
        visit_string(String),
    );

    fn visit_unit<E: DeserializeError>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut elements: A) -> Result<(), A::Error> {
        let MemberScan { aliases, found } = self;
        while let Some(()) = elements.next_element_seed(MemberScan { aliases, found: &mut *found })? {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<(), A::Error> {
        let MemberScan { aliases, found } = self;
        while let Some(JsonString(name)) = members.next_key()? {
            if name == keyword::CONTEXT {
                members.next_value::<IgnoredAny>()?;
            } else if let Some(term) = aliases.redefining_term(&name) {
                let value = members.next_value::<&RawValue>()?;
                if let Ok(value) = JsonLiteral::admit_raw(value) {
                    // clone: the member outlives the borrow of the aliases
                    found.push(HeldMember::new(term.clone(), value));
                }
            } else {
                members.next_value_seed(MemberScan { aliases, found: &mut *found })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        container_terms::TermContainer,
        core_term_aliases::CoreTermAliases,
        held_member::HeldMember,
        held_member_scan::held_members,
        redefining_term::RedefiningTerm,
    };
    use andromeda_json_literal::JsonLiteral;

    fn aliases() -> CoreTermAliases {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("e", "expiresAt");
        aliases.redefine("v", "value");
        aliases.redefine_within("exps", "expiresAt", TermContainer::Set);
        aliases
    }

    fn member(term: RedefiningTerm, value: &str) -> HeldMember {
        HeldMember::new(term, JsonLiteral::admit(value).expect("JSON"))
    }

    #[test]
    fn every_member_under_a_redefining_term_is_found_at_any_depth_in_written_order() {
        let text = br#"{"exps": ["x"], "e": "y", "a": [{"v": 1}, {"b": {"v": {"c": 2}}}, 3, null, true, "s"], "v": 1}"#;
        let v = RedefiningTerm::new("v", "value");
        pretty_assertions::assert_eq!(
            held_members(text, &aliases()).expect("one JSON value"),
            vec![
                member(RedefiningTerm::new("exps", "expiresAt").within(TermContainer::Set), r#"["x"]"#),
                member(v.clone(), "1"),
                member(v.clone(), r#"{"c": 2}"#),
                member(v, "1"),
            ]
        );
    }

    /// A member is read by the processor before anything inside it, so the
    /// members its value holds are found in what it is delivered as.
    #[test]
    fn the_value_of_a_member_under_a_redefining_term_and_a_context_are_not_walked() {
        let text = br#"{"@context": {"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@id"}}, "v": {"v": 1}}"#;
        pretty_assertions::assert_eq!(
            held_members(text, &aliases()).expect("one JSON value"),
            vec![member(RedefiningTerm::new("v", "value"), r#"{"v": 1}"#)]
        );
    }

    #[test]
    fn a_text_that_is_no_json_value_is_refused() {
        assert!(held_members(b"{\"v\": 1", &aliases()).is_err());
        assert!(held_members(b"1 2", &aliases()).is_err());
    }
}
