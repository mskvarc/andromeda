//! The NGSI-LD Null written as a node reference (clause 4.5.0): an object
//! whose one member is an `@id`, or the `id` the core context aliases it to,
//! naming the Null, which JSON-LD expands to the same Null as the string.

use crate::compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName, only};
use andromeda_ngsi_ld_vocabulary::keyword;

/// Whether `node` is an object whose one member is an `@id`, or the `id` the
/// core context aliases it to, naming the NGSI-LD Null.
pub(crate) fn is_null_reference<'n, N: CompactNode<'n>>(node: N) -> bool {
    match node.walk() {
        NodeShape::Object(members) => names_the_null(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether `members` are those of an object whose one member is an `@id`, or
/// the `id` the core context aliases it to, naming the NGSI-LD Null.
pub(crate) fn names_the_null<'n, N: CompactNode<'n>>(members: impl Iterator<Item = (CompactMemberName<'n>, N)>) -> bool {
    only(members).is_some_and(|(name, node)| (name == keyword::ID || name == keyword::ID_ALIAS) && node.is_ngsi_ld_null())
}
