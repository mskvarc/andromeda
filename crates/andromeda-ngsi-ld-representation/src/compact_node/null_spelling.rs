//! The NGSI-LD Null written in place of a whole attribute member (clause
//! 4.5.0), in every spelling JSON-LD expands to the same Null: the string
//! itself, a node reference whose one member is an `@id`, or the `id` the core
//! context aliases it to, naming the Null, a value object holding the Null as
//! its string, the form compaction writes it in under a default language
//! (JSON-LD 1.1 API section 6.3.2), and an array holding any of them alone,
//! which expands as its one element.
//!
//! Under a term typed `@json` the member is one JSON literal, never expanded
//! (JSON-LD 1.1 API, Expansion Algorithm step 13.6), so there the string
//! itself alone is the Null and every other spelling is JSON data.

use crate::{
    compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName, only},
    expansion_key_terms::TermReading,
    reading_members::ReadingMembers,
    string_literal::{ValueObjectReading, value_object_text},
};
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::is_ngsi_ld_null};
use std::borrow::{Borrow, Cow};

/// Whether `member`, written under the term `term` in place of a whole
/// attribute member and shaped as `shape`, is the NGSI-LD Null. A string is
/// told apart from the shape, and an object from the members its reading
/// holds: whole, they are all it has, and narrowed, the object has more
/// members than any spelling of the Null. An array is walked only as far as
/// its second element.
#[must_use]
pub fn is_member_ngsi_ld_null<'n, N: CompactNode<'n>, E>(member: N, shape: &NodeShape<'n, E, ReadingMembers<'n, N>>, term: &str) -> bool {
    match shape {
        NodeShape::String(text) => is_ngsi_ld_null(text),
        NodeShape::Array(_) => single_element(member).is_some_and(|item| item.is_ngsi_ld_null() || is_null_object(item)) && is_expanded(member, term),
        NodeShape::Object(ReadingMembers::Whole(members)) => names_the_null(members.named().map(|(name, node)| (name, *node))) && is_expanded(member, term),
        NodeShape::Object(ReadingMembers::Narrowed(_)) | NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Geometry(_) => false,
    }
}

/// The one element of the array `node` is, when it holds exactly one.
fn single_element<'n, N: CompactNode<'n>>(node: N) -> Option<N> {
    match node.walk() {
        NodeShape::Array(items) => only(items),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => None,
    }
}

/// Whether JSON-LD expands `member` under the term `term`, rather than
/// holding it as one JSON literal.
fn is_expanded<'n, N: CompactNode<'n>>(member: N, term: &str) -> bool {
    member.key_terms().reading_of(term) != Some(TermReading::Literal)
}

/// Whether `node` is an object standing for the NGSI-LD Null.
fn is_null_object<'n, N: CompactNode<'n>>(node: N) -> bool {
    match node.walk() {
        NodeShape::Object(members) => names_the_null(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether `members` are those of an object standing for the NGSI-LD Null: a
/// node reference whose one member names it, or a value object holding it.
/// The reading stops at the member that rules both out: the second member of
/// an object opening with an `@id`, or the first member a value object does
/// not hold.
fn names_the_null<'n, N: CompactNode<'n>, B: Borrow<CompactMemberName<'n>>>(members: impl Iterator<Item = (B, N)>) -> bool {
    let mut members = members.peekable();
    if members
        .peek()
        .is_some_and(|(name, _)| *name.borrow() == keyword::ID || *name.borrow() == keyword::ID_ALIAS)
    {
        return members.next().is_some_and(|(_, node)| node.is_ngsi_ld_null()) && members.next().is_none();
    }
    let mut foreign = false;
    let text = value_object_text(members.map_while(|(name, node)| {
        let keyword = ValueObjectReading::text_keyword(name.borrow());
        foreign = keyword.is_none();
        keyword.map(|keyword| (CompactMemberName::Written(Cow::Borrowed(keyword)), node))
    }));
    !foreign && matches!(text, Ok(Some(text)) if is_ngsi_ld_null(&text))
}
