//! The key of one member of a compacted object.
//!
//! A key the walk selects for a property is remembered for the request, and
//! is checked against the name grammar (ETSI GS CIM 009 v1.9.1 clause 4.6.2)
//! once, when it is selected: a key that is an attribute name carries that
//! name, which the compact model takes for an Attribute or a sub-attribute
//! written under the key without checking its text again. Every other key (a
//! keyword alias, a language tag, a member the processor wrote) carries none,
//! and its text is checked where the model reads it as a name.

use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use derive_more::{Deref, Display};
use derive_where::derive_where;
use std::{str::FromStr, sync::Arc};

/// The key of one member of a compacted object: its text, shared by every
/// object written under it, and the attribute name the walk checked it as.
///
/// Keys are equal and ordered by their text alone, compared as bytes, as a
/// member is looked up: a checked key and one nobody checked are the same key
/// when they spell the same text.
#[derive(Clone, Debug, Deref, Display)]
#[derive_where(PartialEq, Eq, PartialOrd, Ord)]
#[display("{text}")]
pub(crate) struct CompactedKey {
    /// The key as written.
    #[deref(forward)]
    text: Arc<str>,
    /// The attribute name the text is, when the walk checked it; `None` for a
    /// key no check was asked for and for one the grammar refuses.
    #[derive_where(skip)]
    name: Option<Arc<AttributeName>>,
}

impl CompactedKey {
    /// The key `text`, checked as an attribute name.
    pub(crate) fn checked(text: Arc<str>) -> CompactedKey {
        let name = AttributeName::from_str(&text).ok().map(Arc::new);
        CompactedKey { text, name }
    }

    /// The key as the shared string it is.
    pub(crate) const fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// The attribute name the key is, when the walk checked it as one.
    pub(crate) fn name(&self) -> Option<&AttributeName> {
        self.name.as_deref()
    }
}

// Hand-written: a key from its text alone is a key no check was asked for,
// which no derive over the two fields builds.
impl From<Arc<str>> for CompactedKey {
    fn from(text: Arc<str>) -> CompactedKey {
        CompactedKey { text, name: None }
    }
}

#[cfg(test)]
impl CompactedKey {
    /// `name` as the key of a member, checked by nobody.
    pub(crate) fn unchecked(name: &str) -> CompactedKey {
        CompactedKey::from(Arc::<str>::from(name))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compacted::{Compacted, CompactedObject},
        compacted_key::CompactedKey,
    };
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use std::{cmp::Ordering, sync::Arc};

    #[test]
    fn a_checked_key_carries_the_attribute_name_its_text_parses_to() {
        for raw in ["speed", "ex:speed", "https://example.com/vocab#speed", "@type"] {
            let key = CompactedKey::checked(Arc::from(raw));
            pretty_assertions::assert_eq!(&*key, raw);
            pretty_assertions::assert_eq!(key.name().cloned(), raw.parse::<AttributeName>().ok(), "{raw}");
        }
    }

    #[test]
    fn a_key_the_grammar_refuses_carries_no_name() {
        for raw in ["bad name", ""] {
            assert!(CompactedKey::checked(Arc::from(raw)).name().is_none(), "{raw:?}");
        }
    }

    #[test]
    fn a_key_from_its_text_alone_carries_no_name() {
        assert!(CompactedKey::unchecked("speed").name().is_none());
    }

    #[test]
    fn a_checked_key_and_an_unchecked_key_of_one_text_are_one_key() {
        let checked = CompactedKey::checked(Arc::from("speed"));
        let unchecked = CompactedKey::unchecked("speed");
        pretty_assertions::assert_eq!(checked, unchecked);
        pretty_assertions::assert_eq!(checked.cmp(&unchecked), Ordering::Equal);
    }

    #[test]
    fn a_written_object_keeps_the_last_value_of_a_checked_and_an_unchecked_key_of_one_text() {
        for checked_first in [true, false] {
            let (first, last) = if checked_first {
                (CompactedKey::checked(Arc::from("speed")), CompactedKey::unchecked("speed"))
            } else {
                (CompactedKey::unchecked("speed"), CompactedKey::checked(Arc::from("speed")))
            };
            let first_is_checked = first.name().is_some();
            let object = CompactedObject::of_written(vec![(first, Compacted::Boolean(false)), (last, Compacted::Boolean(true))]);
            pretty_assertions::assert_eq!(object.len(), 1, "checked first: {checked_first}");
            let (key, value) = object.iter().next().expect("one member");
            pretty_assertions::assert_eq!(&**key, "speed");
            pretty_assertions::assert_eq!(key.name().is_some(), first_is_checked, "the first key is kept");
            assert!(
                matches!(value, Compacted::Boolean(true)),
                "the last value is kept, checked first: {checked_first}"
            );
        }
    }
}
