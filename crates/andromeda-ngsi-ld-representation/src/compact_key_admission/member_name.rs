//! How a member name of a compact document reads where it stands: kept,
//! dropped with everything under it, or refused.
//!
//! Clause 5.5.7 has terms expanded "as described by the JSON-LD
//! specification", and the JSON-LD 1.1 API Expansion Algorithm drops a key
//! whose term maps to null together with the value under it (step 13.3). The
//! name of an attribute, or of a sub-attribute at any depth, is such a key:
//! clause 4.6.2 restricts only its characters, and clause 4.6.4 concerns the
//! content of values, which a name is not. So a name the context maps to null
//! reads as dropped, and its member is left unread. A foreign member of a
//! geometry is part of the Property value the geometry is, whose content
//! clause 4.6.4 has the broker preserve, so such a name is refused there, as a
//! key inside any other value is.
//!
//! Every other rule reads alike wherever the name stands: a name of keyword
//! form, the empty name and a name the context aliases to a keyword a node
//! object drops are refused, and so, at the top level of a document, is a
//! name aliased to `@list`, which expansion drops there (Expansion Algorithm
//! step 13.4.11.1).

use crate::{
    compact_key_admission::{compact_key_error::CompactKeyError, refuse_dropped, screen_written_key, trail::Trail},
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use derive_more::IsVariant;
use jsonld_syntax::Keyword;

/// Where a member name stands in a document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameStanding {
    /// At the top level of the document: the name of an entity's attribute.
    DocumentTop,
    /// In a node below the top level: the name of a sub-attribute or of an
    /// attribute of an inline entity.
    Attribute,
    /// Beside the members IETF RFC 7946 gives a geometry: the name of a
    /// foreign member, part of the Property value the geometry is.
    ForeignMember,
}

/// How a member name reads where it stands.
#[derive(Clone, Debug, Eq, IsVariant, PartialEq)]
pub enum MemberNameReading {
    /// Expansion keeps the member, under the name.
    Kept,
    /// The context maps the name to null, so expansion drops the member with
    /// everything it holds, and nothing it holds is read.
    Dropped,
    /// The name is refused, located as `/` and the name.
    Refused(CompactKeyError),
}

/// How the member name `name`, standing where `standing` says, reads under
/// `terms`.
#[must_use]
pub fn member_name_reading(name: &str, standing: NameStanding, terms: &ExpansionKeyTerms) -> MemberNameReading {
    if let Err(refusal) = screen_written_key(name, &Trail::Top) {
        return MemberNameReading::Refused(refusal);
    }
    match (terms.reading_of(name), standing) {
        (Some(TermReading::Keyword(Keyword::List)), NameStanding::DocumentTop) => MemberNameReading::Refused(CompactKeyError::DroppedTopLevelList {
            path: Trail::Top.pointer_to(name),
        }),
        (Some(TermReading::Keyword(keyword)), NameStanding::DocumentTop | NameStanding::Attribute | NameStanding::ForeignMember) => {
            refuse_dropped(keyword, name, &Trail::Top).map_or_else(MemberNameReading::Refused, |()| MemberNameReading::Kept)
        }
        (Some(TermReading::NullMapped), NameStanding::DocumentTop | NameStanding::Attribute) => MemberNameReading::Dropped,
        (Some(TermReading::NullMapped), NameStanding::ForeignMember) => MemberNameReading::Refused(CompactKeyError::NullMappedTerm {
            path: Trail::Top.pointer_to(name),
        }),
        (
            Some(TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal) | None,
            NameStanding::DocumentTop | NameStanding::Attribute | NameStanding::ForeignMember,
        ) => MemberNameReading::Kept,
    }
}

/// Refuse the member name `name`, standing where `standing` says, when it
/// reads as refused; a name that reads as kept or as dropped passes.
///
/// # Errors
///
/// Returns the [`CompactKeyError`] of the name, located as `/` and the name.
pub fn screen_member_name(name: &str, standing: NameStanding, terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    match member_name_reading(name, standing, terms) {
        MemberNameReading::Kept | MemberNameReading::Dropped => Ok(()),
        MemberNameReading::Refused(refusal) => Err(refusal),
    }
}
