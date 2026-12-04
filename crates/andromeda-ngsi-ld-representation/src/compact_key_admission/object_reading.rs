//! How JSON-LD 1.1 expansion reads one compact object: as a value, list, set
//! or node object, from the keywords its keys stand for, and what a node
//! object does with a key standing for each keyword.

use crate::{
    compact_node::{CompactNode, NodeMembers},
    expansion_key_terms::ExpansionKeyTerms,
};
use jsonld_syntax::Keyword;

/// What JSON-LD expansion reads an object as, from the keywords its keys
/// stand for (JSON-LD 1.1 sections 9.5, 9.7 and 9.8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ObjectKind {
    /// A value object: a key stands for `@value`.
    Value,
    /// A list object: a key stands for `@list`.
    List,
    /// A set object: a key stands for `@set`.
    Set,
    /// A node object.
    Node,
}

impl ObjectKind {
    /// What expansion reads the object holding `members` as.
    pub(super) fn of<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, terms: &ExpansionKeyTerms) -> ObjectKind {
        let keywords = || members.iter().filter_map(|(name, _)| terms.keyword_of(name));
        if keywords().any(|keyword| keyword == Keyword::Value) {
            ObjectKind::Value
        } else if keywords().any(|keyword| keyword == Keyword::List) {
            ObjectKind::List
        } else if keywords().any(|keyword| keyword == Keyword::Set) {
            ObjectKind::Set
        } else {
            ObjectKind::Node
        }
    }
}

/// What JSON-LD expansion does with a key standing for a keyword in a node
/// object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NodeKey {
    /// The keyword is kept on the node (JSON-LD 1.1 section 9.2).
    Kept,
    /// The keyword makes the object a value, list or set object instead.
    Classifies,
    /// Expansion gives the keyword no expanded value and drops the key.
    Dropped,
    /// A `@context`, which the clause 5.5.7 rule reads.
    Context,
}

/// What a node object makes of a key standing for `keyword`.
pub(super) const fn node_key(keyword: Keyword) -> NodeKey {
    match keyword {
        Keyword::Id | Keyword::Type | Keyword::Graph | Keyword::Included | Keyword::Reverse | Keyword::Index | Keyword::Nest => NodeKey::Kept,
        Keyword::Value | Keyword::List | Keyword::Set => NodeKey::Classifies,
        Keyword::Context => NodeKey::Context,
        Keyword::Base
        | Keyword::Container
        | Keyword::Direction
        | Keyword::Import
        | Keyword::Json
        | Keyword::Language
        | Keyword::None
        | Keyword::Prefix
        | Keyword::Propagate
        | Keyword::Protected
        | Keyword::Version
        | Keyword::Vocab => NodeKey::Dropped,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_key_admission::object_reading::{NodeKey, ObjectKind, node_key},
        compact_node::{CompactNode, NodeShape},
        expansion_key_terms::{ExpansionKeyTerms, TermReading},
        written_json::WrittenJson,
    };
    use jsonld_syntax::Keyword;
    use serde_json::{Value, json};

    /// What expansion reads `value`, an object, as under `terms`.
    fn kind_of(value: &Value, terms: &ExpansionKeyTerms) -> ObjectKind {
        let written = WrittenJson::of(value);
        let NodeShape::Object(members) = written.node().shape() else {
            panic!("{value} is an object");
        };
        ObjectKind::of(&members, terms)
    }

    /// JSON-LD 1.1 API, Expansion Algorithm steps 15 to 17: an object holding
    /// `@value` is a value object whatever else it holds, then one holding
    /// `@list` a list object, then one holding `@set` a set object.
    #[test]
    fn an_object_is_read_by_the_strongest_keyword_its_keys_stand_for() {
        let mut terms = ExpansionKeyTerms::core().clone();
        terms.record("s", TermReading::Keyword(Keyword::Set));
        for (value, kind) in [
            (json!({"@list": [1], "@value": 1}), ObjectKind::Value),
            (json!({"@set": [1], "@list": [1]}), ObjectKind::List),
            (json!({"s": [1], "@index": "i"}), ObjectKind::Set),
            (json!({"@id": "urn:ngsi-ld:A:1", "name": "x"}), ObjectKind::Node),
        ] {
            pretty_assertions::assert_eq!(kind_of(&value, &terms), kind, "{value}");
        }
    }

    /// JSON-LD 1.1 section 9.2 lists the seven keywords a node object keeps
    /// beside terms and IRIs; twelve of the others are dropped from it.
    #[test]
    fn a_node_object_keeps_seven_keywords_and_drops_twelve() {
        let keywords = [
            Keyword::Base,
            Keyword::Container,
            Keyword::Context,
            Keyword::Direction,
            Keyword::Graph,
            Keyword::Id,
            Keyword::Import,
            Keyword::Included,
            Keyword::Index,
            Keyword::Json,
            Keyword::Language,
            Keyword::List,
            Keyword::Nest,
            Keyword::None,
            Keyword::Prefix,
            Keyword::Propagate,
            Keyword::Protected,
            Keyword::Reverse,
            Keyword::Set,
            Keyword::Type,
            Keyword::Value,
            Keyword::Version,
            Keyword::Vocab,
        ];
        let count = |standing: NodeKey| keywords.iter().filter(|keyword| node_key(**keyword) == standing).count();
        pretty_assertions::assert_eq!(
            [
                count(NodeKey::Kept),
                count(NodeKey::Dropped),
                count(NodeKey::Classifies),
                count(NodeKey::Context)
            ],
            [7, 12, 3, 1]
        );
    }
}
