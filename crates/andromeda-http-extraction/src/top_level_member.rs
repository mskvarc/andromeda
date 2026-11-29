//! What a member at the top of a request body is to the body rules, and how
//! its `id` member is read.
//!
//! The clause 6.3.5 rules ask about a body's `@context` and the batch rules
//! about its `id`, which clause 4.4 lets a body spell `@id` and a context
//! alias. Both the walk that admits a body's text and the scan that reads a
//! batch item under its admitted context tell those members apart here.

use andromeda_ngsi_ld_representation::compact_node::context_reading::ContextReading;
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::{
    Deserialize,
    de::{Deserializer, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::{borrow::Cow, fmt};

/// What a member at the top of an object is to the rules on a body's top
/// level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TopLevelMember {
    /// The `@context`.
    Context,
    /// The `id`, spelled `id`, `@id` or under a term the reading takes for it.
    Id,
    /// Any other member, which the rules do not ask about.
    Other,
}

impl TopLevelMember {
    /// What the member `name` is under `reading`.
    pub(crate) fn of(name: &str, reading: ContextReading<'_>) -> TopLevelMember {
        // JSON-LD 1.1 forbids an alias of `@context`, so only the `id` member
        // depends on the aliases.
        match reading.aliases().core_name(Cow::Borrowed(name)).as_ref() {
            keyword::CONTEXT => TopLevelMember::Context,
            keyword::ID_ALIAS => TopLevelMember::Id,
            _other => TopLevelMember::Other,
        }
    }
}

/// The `id` member of an object, when it is a string; any other value is read
/// to its end and is no identifier.
#[derive(Debug)]
pub(crate) struct IdMember(pub(crate) Option<String>);

impl<'de> Deserialize<'de> for IdMember {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<IdMember, D::Error> {
        deserializer.deserialize_any(IdMemberVisitor)
    }
}

/// Reads the `id` member of an object.
#[derive(Clone, Copy, Debug)]
struct IdMemberVisitor;

impl<'de> Visitor<'de> for IdMemberVisitor {
    type Value = IdMember;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: DeserializeError>(self, _value: bool) -> Result<IdMember, E> {
        Ok(IdMember(None))
    }

    fn visit_i64<E: DeserializeError>(self, _value: i64) -> Result<IdMember, E> {
        Ok(IdMember(None))
    }

    fn visit_u64<E: DeserializeError>(self, _value: u64) -> Result<IdMember, E> {
        Ok(IdMember(None))
    }

    fn visit_f64<E: DeserializeError>(self, _value: f64) -> Result<IdMember, E> {
        Ok(IdMember(None))
    }

    fn visit_str<E: DeserializeError>(self, value: &str) -> Result<IdMember, E> {
        Ok(IdMember(Some(value.to_owned())))
    }

    fn visit_string<E: DeserializeError>(self, value: String) -> Result<IdMember, E> {
        Ok(IdMember(Some(value)))
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<IdMember, E> {
        Ok(IdMember(None))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<IdMember, A::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(IdMember(None))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<IdMember, A::Error> {
        while members.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(IdMember(None))
    }
}

#[cfg(test)]
mod tests {
    use crate::top_level_member::{IdMember, TopLevelMember};
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
    };

    /// Clause 4.4: `id` and `@id` are the `id`, and a term the context defines
    /// for `@id` is too once the context is read.
    #[test]
    fn a_member_is_told_apart_under_its_reading() {
        let keywords = ContextReading::keyword_spellings();
        for (name, member) in [
            ("@context", TopLevelMember::Context),
            ("id", TopLevelMember::Id),
            ("@id", TopLevelMember::Id),
            ("eid", TopLevelMember::Other),
            ("type", TopLevelMember::Other),
        ] {
            pretty_assertions::assert_eq!(TopLevelMember::of(name, keywords), member, "{name}");
        }
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("eid", "id");
        let containers = ContainerTerms::none();
        pretty_assertions::assert_eq!(TopLevelMember::of("eid", ContextReading::new(&aliases, &containers)), TopLevelMember::Id);
    }

    #[test]
    fn only_a_string_id_is_an_identifier() {
        let id = |text: &str| serde_json::from_str::<IdMember>(text).expect("valid JSON").0;
        pretty_assertions::assert_eq!(id(r#""urn:ngsi-ld:T:1""#).as_deref(), Some("urn:ngsi-ld:T:1"));
        for text in ["5", "null", "[1,2]", r#"{"a":[1,{"b":null}]}"#, "true"] {
            pretty_assertions::assert_eq!(id(text), None, "{text}");
        }
    }
}
