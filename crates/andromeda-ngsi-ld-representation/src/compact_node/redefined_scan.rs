//! Whether a member of a compact node, at any depth, is written under a term
//! that redefines a core term.
//!
//! A typed member whose objects hold core terms of their own (an `objectList`
//! entry's `object`, a geometry's `coordinates`) is decoded whole. When one of
//! those members is written under a term that redefines its core term, the
//! JSON-LD processor decides the whole typed member under the terms it is
//! written with, and its reader holds it as written instead of decoding it.

use crate::compact_node::{CompactNode, NodeShape};

/// Whether a member of `node`, at any depth, is written under a term that
/// redefines a core term. A node read under no such term answers without
/// being walked.
pub fn holds_redefined_member<'n, N: CompactNode<'n>>(node: N) -> bool {
    node.redefines_core_terms() && reaches_redefined_member(node)
}

/// Whether walking `node` reaches a member marked as redefined.
fn reaches_redefined_member<'n, N: CompactNode<'n>>(node: N) -> bool {
    match node.walk() {
        NodeShape::Array(mut items) => items.any(reaches_redefined_member),
        NodeShape::Object(mut members) => members.any(|(name, member)| name.redefining_term().is_some() || reaches_redefined_member(member)),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_node::{context_reading::ContextReading, redefined_scan::holds_redefined_member},
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
    };
    use andromeda_json_literal::piece::JsonPiece;
    use serde_json::value::RawValue;

    #[test]
    fn a_redefined_member_is_found_at_any_depth_and_only_under_a_redefining_term() {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("o", "object");
        aliases.redefine("t", "object");
        let containers = ContainerTerms::none();
        let reading = ContextReading::new(&aliases, &containers);
        let nested = RawValue::from_string(r#"[{"o": "urn:a"}, {"x": [{"t": "Building"}]}]"#.to_owned()).expect("JSON");
        assert!(holds_redefined_member(reading.read(JsonPiece::new(&nested))));
        let faithful = RawValue::from_string(r#"[{"o": "urn:a"}, {"object": "urn:b"}]"#.to_owned()).expect("JSON");
        assert!(!holds_redefined_member(reading.read(JsonPiece::new(&faithful))));
        let mut plain = CoreTermAliases::none();
        plain.alias("t", "object");
        assert!(!holds_redefined_member(ContextReading::new(&plain, &containers).read(JsonPiece::new(&nested))));
    }
}
