//! The name of one member of a compact object, as a walk of the object hands
//! it over.
//!
//! A writer that checked a member name against the name grammar (ETSI GS CIM
//! 009 v1.9.1 clause 4.6.2) hands the checked attribute name over in place of
//! the text, so a reader takes the name without checking the text again. A
//! name read from text, and a name a layer reads as another name, is handed
//! over as text and checked when it is read as an attribute name, with the
//! same refusal.
//!
//! A name takes no more room than its text alone, so the members a text
//! reader collects are handed over in the vector they were read into.
//!
//! A member written under a term that redefines a core term is handed over
//! under the core term's name, marked with the term, so that its reader places
//! it as the core member and leaves its value to the JSON-LD processor.

use crate::redefining_term::RedefiningTerm;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, reference::NgsiLdReferenceError};
use derive_more::Display;
use std::{borrow::Cow, iter::Map, ops::Deref, str::FromStr, vec::IntoIter};

/// The name of one member of a compact object.
#[derive(Debug, Clone, Display)]
pub enum CompactMemberName<'n> {
    /// A name as written, which nobody checked.
    Written(Cow<'n, str>),
    /// A name its writer checked as this attribute name, whose text it is.
    Checked(&'n AttributeName),
    /// A member written under a term that redefines the core term whose name
    /// this is.
    #[display("{}", _0.core())]
    Redefined(&'n RedefiningTerm),
}

/// The members a text reader collected, each handed over under its name as
/// written.
pub type WrittenMembers<'n, N> = Map<IntoIter<(Cow<'n, str>, N)>, fn((Cow<'n, str>, N)) -> (CompactMemberName<'n>, N)>;

impl<'n> CompactMemberName<'n> {
    /// The name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            CompactMemberName::Written(text) => text,
            CompactMemberName::Checked(name) => name.as_str(),
            CompactMemberName::Redefined(term) => term.core(),
        }
    }

    /// The term the member was written under, when that term redefines the
    /// core term whose name this is.
    #[must_use]
    pub const fn redefining_term(&self) -> Option<&'n RedefiningTerm> {
        match self {
            CompactMemberName::Redefined(term) => Some(*term),
            CompactMemberName::Written(_) | CompactMemberName::Checked(_) => None,
        }
    }

    /// The name written as `text`, checked by its writer as `checked` when
    /// that is given, whose text it then is.
    #[must_use]
    pub fn of_parts(text: Cow<'n, str>, checked: Option<&'n AttributeName>) -> CompactMemberName<'n> {
        match checked {
            Some(name) => CompactMemberName::Checked(name),
            None => CompactMemberName::Written(text),
        }
    }

    /// The text of the name and the attribute name its writer checked it as,
    /// if one did, given up.
    #[must_use]
    pub fn into_parts(self) -> (Cow<'n, str>, Option<&'n AttributeName>) {
        match self {
            CompactMemberName::Written(text) => (text, None),
            CompactMemberName::Checked(name) => (Cow::Borrowed(name.as_str()), Some(name)),
            CompactMemberName::Redefined(term) => (Cow::Borrowed(term.core()), None),
        }
    }

    /// The text of the name, given up.
    #[must_use]
    pub fn into_text(self) -> Cow<'n, str> {
        match self {
            CompactMemberName::Written(text) => text,
            CompactMemberName::Checked(name) => Cow::Borrowed(name.as_str()),
            CompactMemberName::Redefined(term) => Cow::Borrowed(term.core()),
        }
    }

    /// The attribute name the member is named by: the checked name, or the
    /// text checked now.
    ///
    /// # Errors
    ///
    /// Returns the [`NgsiLdReferenceError`] of a text that is no attribute
    /// name.
    pub fn attribute_name(&self) -> Result<AttributeName, NgsiLdReferenceError> {
        match self {
            CompactMemberName::Written(text) => AttributeName::from_str(text),
            // clone: the typed member owns its name, the writer keeps the checked one
            CompactMemberName::Checked(name) => Ok((*name).clone()),
            CompactMemberName::Redefined(term) => AttributeName::from_str(term.core()),
        }
    }

    /// The members `members` lists, each under its name as written, handed
    /// over in the vector that holds them.
    pub fn written_members<N>(members: Vec<(Cow<'n, str>, N)>) -> WrittenMembers<'n, N> {
        members.into_iter().map(|(name, node)| (CompactMemberName::Written(name), node))
    }
}

// Hand-written: the variants hold a `Cow<str>`, a `&AttributeName` and a
// `&RedefiningTerm` standing for its core term's name, which dereference to
// different targets, so no derive yields the `&str` each is the text of.
impl Deref for CompactMemberName<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

// Hand-written: no derive compares a name with a string.
impl PartialEq<str> for CompactMemberName<'_> {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

// Hand-written: as the comparison with `str`, for the `&str` constants member
// names are compared with.
impl PartialEq<&str> for CompactMemberName<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[cfg(test)]
mod tests {
    use crate::{compact_node::compact_member_name::CompactMemberName, core_term_aliases::CoreTermAliases, redefining_term::RedefiningTerm};
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use std::{borrow::Cow, mem::size_of};

    #[test]
    fn a_checked_name_reads_as_the_attribute_name_its_text_parses_to() {
        for raw in ["speed", "ex:speed", "https://example.com/vocab#speed"] {
            let name: AttributeName = raw.parse().expect(raw);
            let member = CompactMemberName::Checked(&name);
            pretty_assertions::assert_eq!(member.as_str(), raw);
            pretty_assertions::assert_eq!(member.attribute_name().expect(raw), raw.parse::<AttributeName>().expect(raw));
        }
    }

    #[test]
    fn a_written_name_is_checked_when_it_is_read_and_refused_as_its_text_is() {
        pretty_assertions::assert_eq!(
            CompactMemberName::Written(Cow::Borrowed("speed")).attribute_name().expect("a name"),
            "speed".parse::<AttributeName>().expect("a name")
        );
        let refused = CompactMemberName::Written(Cow::Borrowed("bad name")).attribute_name().expect_err("a space");
        pretty_assertions::assert_eq!(refused.to_string(), "bad name".parse::<AttributeName>().expect_err("a space").to_string());
    }

    #[test]
    fn a_name_read_through_an_alias_loses_its_check_and_one_no_alias_names_keeps_it() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("loc", "location");
        let name: AttributeName = "loc".parse().expect("a name");
        let renamed = aliases.member_name(CompactMemberName::Checked(&name));
        pretty_assertions::assert_eq!(renamed.as_str(), "location");
        assert!(matches!(renamed, CompactMemberName::Written(_)), "{renamed:?}");
        let other: AttributeName = "speed".parse().expect("a name");
        let kept = aliases.member_name(CompactMemberName::Checked(&other));
        assert!(matches!(kept, CompactMemberName::Checked(checked) if checked == &other), "{kept:?}");
    }

    #[test]
    fn a_redefined_name_reads_as_its_core_term_and_names_the_term_written() {
        let term = RedefiningTerm::new("payload", "json");
        let name = CompactMemberName::Redefined(&term);
        pretty_assertions::assert_eq!((name.as_str(), name.to_string()), ("json", "json".to_owned()));
        pretty_assertions::assert_eq!(name.redefining_term().map(|term| term.term().as_str()), Some("payload"));
        assert!(CompactMemberName::Written(Cow::Borrowed("json")).redefining_term().is_none());
    }

    #[test]
    fn a_name_takes_no_more_room_than_its_text_alone() {
        pretty_assertions::assert_eq!(size_of::<CompactMemberName<'_>>(), size_of::<Cow<'_, str>>());
    }
}
