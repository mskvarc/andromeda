//! How JSON-LD 1.1 expansion reads one compact object: what each of its keys
//! stands for, read once, the object read as a value, list, set or node
//! object from the keywords among them, and what a node object does with a
//! key standing for each keyword.

use crate::{
    compact_node::{CompactNode, NodeMembers},
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use jsonld_syntax::Keyword;
use smallvec::SmallVec;

/// How many keys an object's reading holds without allocating.
const KEYS_IN_PLACE: usize = 16;

/// What expansion makes of one object: the reading of each key, in member
/// order, and what the object is read as.
#[derive(Debug)]
pub(super) struct ObjectReading {
    /// What each key stands for when otherwise than a term, in member order.
    keys: SmallVec<[Option<TermReading>; KEYS_IN_PLACE]>,
    /// What expansion reads the object as.
    kind: ObjectKind,
}

impl ObjectReading {
    /// The reading of the object holding `members`, each key read once
    /// through `terms`.
    pub(super) fn of<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>, terms: &ExpansionKeyTerms) -> ObjectReading {
        let keys: SmallVec<[Option<TermReading>; KEYS_IN_PLACE]> = members.iter().map(|(name, _)| terms.reading_of(name)).collect();
        let kind = keys.iter().map(|key| ObjectKind::called_for(*key)).min().unwrap_or(ObjectKind::Node);
        ObjectReading { keys, kind }
    }

    /// What each key stands for when otherwise than a term, in member order.
    pub(super) fn keys(&self) -> &[Option<TermReading>] {
        &self.keys
    }

    /// What expansion reads the object as.
    pub(super) const fn kind(&self) -> ObjectKind {
        self.kind
    }
}

/// What JSON-LD expansion reads an object as, from the keywords its keys
/// stand for (JSON-LD 1.1 sections 9.5, 9.7 and 9.8).
///
/// Declared from the strongest reading to the weakest: an object is read as
/// the first one any of its keys calls for (JSON-LD 1.1 API, Expansion
/// Algorithm steps 15 to 17).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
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
    /// What a key reading `key` calls the object holding it.
    const fn called_for(key: Option<TermReading>) -> ObjectKind {
        match key {
            Some(TermReading::Keyword(Keyword::Value)) => ObjectKind::Value,
            Some(TermReading::Keyword(Keyword::List)) => ObjectKind::List,
            Some(TermReading::Keyword(Keyword::Set)) => ObjectKind::Set,
            Some(TermReading::Keyword(_) | TermReading::LanguageMap | TermReading::KeyedMap | TermReading::Literal | TermReading::NullMapped) | None => {
                ObjectKind::Node
            }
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
        compact_key_admission::object_reading::{NodeKey, ObjectKind, ObjectReading, node_key},
        compact_node::{CompactNode, NodeShape},
        expansion_key_terms::{ExpansionKeyTerms, TermReading},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use jsonld_syntax::Keyword;
    use serde_json::{Value, json, value::RawValue};

    /// What expansion makes of the object written as `text` under `terms`:
    /// what it reads the object as, and what each key stands for.
    fn reading_of(text: &str, terms: &ExpansionKeyTerms) -> (ObjectKind, Vec<Option<TermReading>>) {
        let written = RawValue::from_string(text.to_owned()).expect("the fixture is JSON");
        let NodeShape::Object(members) = JsonPiece::new(&written).shape() else {
            panic!("{text} is an object");
        };
        let reading = ObjectReading::of(&members, terms);
        (reading.kind(), reading.keys().to_vec())
    }

    /// What expansion reads `value`, an object, as under `terms`.
    fn kind_of(value: &Value, terms: &ExpansionKeyTerms) -> ObjectKind {
        reading_of(&value.to_string(), terms).0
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

    /// Each key is read once, in member order, as the keyword it is spelled as
    /// or the term the context records it as; an object holding more keys
    /// than are held in place is read the same.
    #[test]
    fn each_key_of_an_object_is_read_in_member_order() {
        let mut terms = ExpansionKeyTerms::core().clone();
        terms.record("dropped", TermReading::NullMapped);
        pretty_assertions::assert_eq!(
            reading_of(r#"{"@value": 1, "type": "T", "dropped": 2, "speed": 3, "languageMap": {}}"#, &terms),
            (
                ObjectKind::Value,
                vec![
                    Some(TermReading::Keyword(Keyword::Value)),
                    Some(TermReading::Keyword(Keyword::Type)),
                    Some(TermReading::NullMapped),
                    None,
                    Some(TermReading::LanguageMap)
                ]
            )
        );
        let mut wide = serde_json::Map::new();
        for index in 0..40 {
            wide.insert(format!("k{index:02}"), json!(index));
        }
        wide.insert("z".to_owned(), json!({"@list": []}));
        wide.insert("@list".to_owned(), json!([1]));
        let (kind, keys) = reading_of(&Value::Object(wide).to_string(), &terms);
        pretty_assertions::assert_eq!(kind, ObjectKind::List);
        pretty_assertions::assert_eq!(keys.len(), 42);
        pretty_assertions::assert_eq!(keys.iter().filter(|key| **key == Some(TermReading::Keyword(Keyword::List))).count(), 1);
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
