//! The member names of an expanded JSON-LD object, read once.
//!
//! Every object of an expanded document is keyed by JSON-LD keywords and by
//! expanded names. The key is classified as it is read, so the visitors match
//! on a typed key rather than comparing strings. A name is read as the wider
//! expanded name a member of a structured value may carry, borrowed from the
//! document where the reader lends it: most names of an attribute instance are
//! the NGSI-LD members it knows, matched as text and never copied. A member a
//! reader holds on to is copied then; an entity or an attribute instance,
//! whose members are attributes and NGSI-LD members, narrows it to an
//! [`AttributeName`] with [`attribute_key`].

use crate::{
    expanded_value_name::{ExpandedValueNameError, WrittenValueName},
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::{
    Deserialize,
    Deserializer,
    de::{Error, Visitor},
};
use std::{borrow::Cow, fmt};

/// One member name of an expanded object.
#[derive(Debug)]
pub(crate) enum ObjectKey<'de> {
    /// `@id`.
    Id,
    /// `@type`.
    Type,
    /// `@value`.
    Value,
    /// `@language`.
    Language,
    /// `@direction`.
    Direction,
    /// `@list`.
    List,
    /// Any other keyword, which the entity model admits nowhere.
    OtherKeyword,
    /// An expanded name.
    Name(WrittenValueName<'de>),
    /// A member name expansion never produces.
    InvalidName(ExpandedValueNameError),
}

impl<'de> ObjectKey<'de> {
    /// The keyword `text` is, when it is one.
    fn keyword(text: &str) -> Option<ObjectKey<'de>> {
        match text {
            keyword::ID => Some(ObjectKey::Id),
            keyword::TYPE => Some(ObjectKey::Type),
            keyword::VALUE => Some(ObjectKey::Value),
            keyword::LANGUAGE => Some(ObjectKey::Language),
            keyword::DIRECTION => Some(ObjectKey::Direction),
            keyword::LIST => Some(ObjectKey::List),
            other if other.starts_with('@') => Some(ObjectKey::OtherKeyword),
            _name => None,
        }
    }

    /// The name `text` is, which is no keyword.
    fn name(text: Cow<'de, str>) -> ObjectKey<'de> {
        WrittenValueName::new(text).map_or_else(ObjectKey::InvalidName, ObjectKey::Name)
    }
}

/// The attribute name the member `name` of an entity or an attribute instance
/// is keyed by.
///
/// # Errors
///
/// Returns [`EntityRefusal::ExpandedAttributeName`] for a name that is no
/// attribute name.
pub(crate) fn attribute_key(name: &WrittenValueName<'_>) -> Result<AttributeName, EntityRefusal> {
    name.as_str().parse::<AttributeName>().map_err(EntityRefusal::ExpandedAttributeName)
}

impl<'de> Deserialize<'de> for ObjectKey<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ObjectKey<'de>, D::Error> {
        deserializer.deserialize_str(ObjectKeyVisitor)
    }
}

/// Reads one member name.
struct ObjectKeyVisitor;

impl<'de> Visitor<'de> for ObjectKeyVisitor {
    type Value = ObjectKey<'de>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a member name")
    }

    fn visit_borrowed_str<E: Error>(self, text: &'de str) -> Result<ObjectKey<'de>, E> {
        Ok(ObjectKey::keyword(text).unwrap_or_else(|| ObjectKey::name(Cow::Borrowed(text))))
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<ObjectKey<'de>, E> {
        Ok(ObjectKey::keyword(text).unwrap_or_else(|| ObjectKey::name(Cow::Owned(text.to_owned()))))
    }

    fn visit_string<E: Error>(self, text: String) -> Result<ObjectKey<'de>, E> {
        Ok(ObjectKey::keyword(&text).unwrap_or_else(|| ObjectKey::name(Cow::Owned(text))))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        codec::object_key::{ObjectKey, attribute_key},
        refusal::EntityRefusal,
    };

    #[test]
    fn keywords_and_names_are_told_apart() {
        assert!(matches!(sonic_rs::from_str::<ObjectKey>(r#""@value""#), Ok(ObjectKey::Value)));
        assert!(matches!(sonic_rs::from_str::<ObjectKey>(r#""@index""#), Ok(ObjectKey::OtherKeyword)));
        assert!(matches!(sonic_rs::from_str::<ObjectKey>(r#""https://ex.org/a""#), Ok(ObjectKey::Name(_))));
        assert!(matches!(sonic_rs::from_str::<ObjectKey>(r#""""#), Ok(ObjectKey::InvalidName(_))));
    }

    /// A member of a structured value keeps the name expansion made of its key;
    /// an attribute is held to the name grammar.
    #[test]
    fn a_name_with_a_space_is_a_value_member_but_no_attribute() {
        let Ok(ObjectKey::Name(name)) = sonic_rs::from_str::<ObjectKey>(r#""https://ex.org/opening hours""#) else {
            panic!("a value member name");
        };
        assert!(matches!(attribute_key(&name), Err(EntityRefusal::ExpandedAttributeName(_))));
    }
}
