//! A string a writer holds as text, read as a compact node.
//!
//! A writer holding a string typed (an identifier, a term, a unit code) hands
//! it over as the text it holds: no JSON text is written for it, and a reader
//! takes the text without parsing anything.

use crate::compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use serde::de::{DeserializeSeed, value::BorrowedStrDeserializer};
use std::{borrow::Cow, iter::Empty};

/// A string node: the text of the string, unescaped and borrowed.
#[derive(Clone, Copy, Debug)]
pub struct StringNode<'n>(&'n str);

impl<'n> StringNode<'n> {
    /// The node of the string `text`.
    #[must_use]
    pub const fn new(text: &'n str) -> StringNode<'n> {
        StringNode(text)
    }
}

impl<'n> CompactNode<'n> for StringNode<'n> {
    type Elements = Empty<StringNode<'n>>;
    type Members = Empty<(CompactMemberName<'n>, StringNode<'n>)>;

    fn walk(self) -> NodeShape<'n, Self::Elements, Self::Members> {
        NodeShape::String(Cow::Borrowed(self.0))
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::string(self.0)
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        // Handed over borrowed, as the text of a document hands a string over:
        // some types (a UN/CEFACT unit code) decode only from a borrowed
        // string.
        seed.deserialize(BorrowedStrDeserializer::new(self.0))
    }
}

#[cfg(test)]
mod tests {
    use crate::compact_node::{CompactNode, NodeKind, NodeShape, string_node::StringNode};
    use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use serde_json::value::RawValue;
    use std::borrow::Cow;

    #[test]
    fn a_string_node_is_the_string_it_borrows() {
        let text = "urn:ngsi-ld:Vehicle:1";
        assert!(matches!(StringNode::new(text).walk(), NodeShape::String(Cow::Borrowed(read)) if read == text));
        pretty_assertions::assert_eq!(StringNode::new(text).node_kind(), NodeKind::Leaf);
        assert!(!StringNode::new(text).is_null());
    }

    /// IETF RFC 8259 section 7: the literal of a string escapes what the
    /// grammar reserves.
    #[test]
    fn a_string_node_is_the_literal_of_its_string() {
        let literal = StringNode::new("say \"hi\"\n").literal().expect("a literal");
        pretty_assertions::assert_eq!(literal.text(), r#""say \"hi\"\n""#);
        pretty_assertions::assert_eq!(literal, JsonLiteral::admit(r#""say \"hi\"\n""#).expect("a literal"));
    }

    #[test]
    fn a_string_node_decodes_as_the_same_string_written_as_text_does() {
        let text = "urn:ngsi-ld:Vehicle:1";
        let written = RawValue::from_string(format!("\"{text}\"")).expect("JSON");
        let from_node: Identifier = StringNode::new(text).decoded().expect("an identifier");
        let from_text: Identifier = JsonPiece::new(&written).decoded().expect("an identifier");
        pretty_assertions::assert_eq!(from_node, from_text);
    }
}
