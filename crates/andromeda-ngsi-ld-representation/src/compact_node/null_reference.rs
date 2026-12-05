//! The NGSI-LD Null written as an object (clause 4.5.0): a node reference
//! whose one member is an `@id`, or the `id` the core context aliases it to,
//! naming the Null, or a value object holding the Null as its string, each of
//! which JSON-LD expands to the same Null as the string.

use crate::{
    compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName},
    string_literal::ValueObjectReading,
};
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::is_ngsi_ld_null};

/// Whether `node` is an object standing for the NGSI-LD Null.
pub(crate) fn is_null_object<'n, N: CompactNode<'n>>(node: N) -> bool {
    match node.walk() {
        NodeShape::Object(members) => names_the_null(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether `members` are those of an object standing for the NGSI-LD Null: a
/// node reference whose one member names it, or a value object holding it.
/// The members are read once, and only those the two readings name are looked
/// into.
pub(crate) fn names_the_null<'n, N: CompactNode<'n>>(members: impl Iterator<Item = (CompactMemberName<'n>, N)>) -> bool {
    let mut value_object = ValueObjectReading::default();
    let mut count = 0_usize;
    let mut reference = false;
    for (name, node) in members {
        count += 1;
        reference = (name == keyword::ID || name == keyword::ID_ALIAS) && node.is_ngsi_ld_null();
        let text = if ValueObjectReading::reads_text_of(&name) { node.text() } else { None };
        value_object.read(name.into_text(), text);
    }
    (count == 1 && reference) || matches!(value_object.finish(), Ok(Some(text)) if is_ngsi_ld_null(&text))
}
