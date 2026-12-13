//! The expanded name of one member of the expanded tree (JSON-LD 1.1 expansion
//! algorithm step 13.3).
//!
//! A key the typed walk expands names the term the processed context keeps
//! for that key, so the name shares the term rather than copying its text. A
//! name of the processor's expanded document keeps the identifier the document
//! gave up, and a name the broker writes itself is the constant it spells.

use crate::term_scope::ExpandedTerm;
use jsonld::Term;
use std::hash::{Hash, Hasher};

/// The expanded name of one member: the text of the identifier its key
/// expanded to, an IRI, a blank node identifier or text naming neither.
#[derive(Clone, Debug)]
pub(crate) enum MemberName {
    /// The identifier a key expanded to.
    Expanded(ExpandedTerm),
    /// A name the broker spells itself.
    Spelled(&'static str),
}

impl MemberName {
    /// The name of the member whose key expanded to `term`; `None` for a
    /// term that names no member: `null`, a keyword, or text with no `:`,
    /// which expansion drops.
    #[must_use]
    pub(crate) fn of(term: ExpandedTerm) -> Option<MemberName> {
        let names_a_member = match term.as_ref() {
            Term::Id(id) => id.as_str().contains(':'),
            Term::Null | Term::Keyword(_) => false,
        };
        names_a_member.then_some(MemberName::Expanded(term))
    }

    /// The text of the name.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        match self {
            MemberName::Expanded(term) => term.as_str(),
            MemberName::Spelled(name) => name,
        }
    }
}

// Hand-written: a name is its text however it is held, so a term and a
// constant spelling one text are one name, which a derive over the two
// variants would not see.
impl PartialEq for MemberName {
    fn eq(&self, other: &MemberName) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for MemberName {}

// Hand-written for the same reason as equality: the text alone is hashed.
impl Hash for MemberName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

// Hand-written: no derive compares a name with a string.
impl PartialEq<str> for MemberName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

// Hand-written: as the comparison with `str`, for the `&str` constants member
// names are compared with.
impl PartialEq<&str> for MemberName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[cfg(test)]
mod tests {
    use crate::member_name::MemberName;
    use jsonld::{Id, Term, syntax::Keyword};
    use std::{
        collections::hash_map::DefaultHasher,
        hash::{Hash, Hasher},
        sync::Arc,
    };

    /// The name of a member whose key expanded to the identifier `text`.
    fn expanded(text: &str) -> Option<MemberName> {
        MemberName::of(Arc::new(Term::Id(Id::from_string(text.to_owned()))))
    }

    fn hashed(name: &MemberName) -> u64 {
        let mut hasher = DefaultHasher::new();
        name.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn a_name_is_the_text_of_the_identifier_its_key_expanded_to() {
        for text in ["https://example.org/speed", "_:b0", "urn:ngsi-ld:a b"] {
            pretty_assertions::assert_eq!(expanded(text).as_ref().map(MemberName::as_str), Some(text));
        }
    }

    /// JSON-LD 1.1 expansion algorithm step 13.3: a key that expands to no
    /// identifier, or to text with no `:`, is dropped.
    #[test]
    fn a_key_expanding_to_null_a_keyword_or_text_without_a_colon_names_no_member() {
        assert!(expanded("speed").is_none());
        assert!(MemberName::of(Arc::new(Term::Null)).is_none());
        assert!(MemberName::of(Arc::new(Term::Keyword(Keyword::Value))).is_none());
    }

    #[test]
    fn an_expanded_name_and_a_spelled_one_of_one_text_are_one_name() {
        let spelled = MemberName::Spelled("https://example.org/speed");
        let expanded = expanded("https://example.org/speed").expect("a member name");
        pretty_assertions::assert_eq!(expanded, spelled);
        pretty_assertions::assert_eq!(hashed(&expanded), hashed(&spelled));
        assert!(expanded == "https://example.org/speed" && expanded != "https://example.org/other");
    }
}
