//! An instant a writer holds typed, read as a compact node.
//!
//! An instant member (`observedAt`, `createdAt`, `expiresAt`, ...) is a JSON
//! string of the one spelling the broker writes every instant with. A writer
//! holding the instant hands it over as itself, and the node spells it when it
//! is read: the spelling is written once, into the string the reader takes
//! over, and no JSON text is written for it.

use crate::compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName, string_node::StringNode};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_lexicon::time::rendering::instant_text;
use chrono::{DateTime, Utc};
use serde::de::DeserializeSeed;
use std::{borrow::Cow, iter::Empty};

/// An instant node: the string spelling the instant.
#[derive(Clone, Copy, Debug)]
pub struct InstantNode(DateTime<Utc>);

impl InstantNode {
    /// The node of the instant `instant`.
    #[must_use]
    pub const fn new(instant: DateTime<Utc>) -> InstantNode {
        InstantNode(instant)
    }
}

impl<'n> CompactNode<'n> for InstantNode {
    type Elements = Empty<InstantNode>;
    type Members = Empty<(CompactMemberName<'n>, InstantNode)>;

    fn walk(self) -> NodeShape<'n, Self::Elements, Self::Members> {
        NodeShape::String(Cow::Owned(instant_text(self.0)))
    }

    fn literal(self) -> Result<JsonLiteral, JsonLiteralError> {
        JsonLiteral::string(&instant_text(self.0))
    }

    fn decoded_by<T, S: for<'de> DeserializeSeed<'de, Value = T>>(self, seed: S) -> Result<T, serde_json::Error> {
        StringNode::new(&instant_text(self.0)).decoded_by(seed)
    }
}

#[cfg(test)]
mod tests {
    use crate::compact_node::{CompactNode, NodeShape, instant_node::InstantNode};
    use chrono::{DateTime, TimeDelta, TimeZone, Utc};
    use std::borrow::Cow;

    /// A whole-second instant.
    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).single().expect("a valid instant")
    }

    /// Clause 4.6.3: the spelling carries the precision the instant has at
    /// the microsecond.
    #[test]
    fn an_instant_node_is_the_string_spelling_the_instant() {
        for (instant, spelled) in [
            (noon(), "2026-01-01T12:00:00Z"),
            (noon() + TimeDelta::milliseconds(250), "2026-01-01T12:00:00.250Z"),
            (noon() + TimeDelta::microseconds(123_456), "2026-01-01T12:00:00.123456Z"),
        ] {
            assert!(
                matches!(InstantNode::new(instant).walk(), NodeShape::String(Cow::Owned(text)) if text == spelled),
                "{spelled}"
            );
        }
    }

    #[test]
    fn an_instant_node_is_the_literal_of_its_spelling() {
        let literal = InstantNode::new(noon()).literal().expect("a literal");
        pretty_assertions::assert_eq!(literal.text(), r#""2026-01-01T12:00:00Z""#);
    }

    #[test]
    fn an_instant_node_decodes_as_its_spelling() {
        let decoded: String = InstantNode::new(noon()).decoded().expect("a string");
        pretty_assertions::assert_eq!(decoded, "2026-01-01T12:00:00Z");
    }
}
