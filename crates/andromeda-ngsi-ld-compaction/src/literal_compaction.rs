//! Compacting a `@json` value object (JSON-LD 1.1 API, Value Compaction).
//!
//! A `@json` value under a term whose type mapping is `@json` compacts to its
//! JSON unchanged: the value object's `@type` matches the term's type mapping,
//! so the result is the value of its `@value`. The model holds that JSON as
//! the admitted text of a literal, so the walk reads it from the text into
//! the compacted tree in one pass, as the tree holds the processor's answer:
//! every number in its spelling, every string unescaped, and every object's
//! members in the order of their names. Neither the processor's own tree of
//! the literal nor the copy its compaction returns is built. Under any other
//! term the processor compacts the value object.

use crate::{
    compacted::{Compacted, CompactedMember, CompactedObject},
    compacted_key::CompactedKey,
    selection::SelectedTerm,
    term_context::TermContext,
    undecidable::Undecidable,
    value_rule::ValueRule,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_number::json_value::json_tokens::{JsonToken, JsonTokens};
use jsonld::{Value, syntax::NumberBuf};
use std::sync::Arc;

impl TermContext {
    /// A `@json` value object holding `literal`, compacted under `key`: the
    /// literal's JSON where the key's term is typed `@json`, by the processor
    /// otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnrepresentableValue`] for a literal the
    /// processor's JSON reader refuses, and the processor's refusal of the
    /// value object.
    pub(crate) fn json_value<'a>(&self, literal: &JsonLiteral, key: &SelectedTerm) -> Result<Compacted<'a>, Undecidable> {
        match key.values() {
            ValueRule::Json => literal_tree(literal),
            ValueRule::Bare | ValueRule::BareUnlessString | ValueRule::DateTime | ValueRule::Identifier | ValueRule::Processor => {
                let json = literal.to_processor_json().map_err(|_| Undecidable::UnrepresentableValue)?;
                self.processor_value(&Value::Json(json), key.key())
            }
        }
    }
}

/// One container open around the value being read.
enum Open {
    /// An array, and its elements read so far.
    Array(Vec<Compacted<'static>>),
    /// An object, its members read so far, and the key of the member being
    /// read.
    Object(Vec<CompactedMember<'static>>, Option<CompactedKey>),
}

/// The JSON `literal` holds, as the compacted tree holds it.
///
/// # Errors
///
/// Returns [`Undecidable::UnrepresentableValue`] for text the JSON reader
/// refuses or a number the processor's number type refuses, neither of which
/// an admitted literal holds.
pub(crate) fn literal_tree(literal: &JsonLiteral) -> Result<Compacted<'static>, Undecidable> {
    let mut tokens = JsonTokens::of_text(literal.text());
    let mut open: Vec<Open> = Vec::new();
    while let Some(token) = tokens.next_token().map_err(|_| Undecidable::UnrepresentableValue)? {
        let finished = match token {
            JsonToken::Null => Compacted::Null,
            JsonToken::Boolean(flag) => Compacted::Boolean(flag),
            JsonToken::Number(spelling) => Compacted::Number(spelling.parse::<NumberBuf>().map_err(|_| Undecidable::UnrepresentableValue)?),
            JsonToken::String(text) => Compacted::String(Arc::from(text.as_str())),
            JsonToken::MemberName(name) => {
                if let Some(Open::Object(_, key)) = open.last_mut() {
                    *key = Some(CompactedKey::from(Arc::<str>::from(name.as_str())));
                }
                continue;
            }
            JsonToken::ArrayStart => {
                open.push(Open::Array(Vec::new()));
                continue;
            }
            JsonToken::ObjectStart => {
                open.push(Open::Object(Vec::new(), None));
                continue;
            }
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => match open.pop() {
                Some(Open::Array(items)) => Compacted::Array(items),
                Some(Open::Object(members, _)) => Compacted::Object(CompactedObject::of_written(members)),
                None => return Err(Undecidable::UnrepresentableValue),
            },
        };
        match open.last_mut() {
            Some(Open::Array(items)) => items.push(finished),
            Some(Open::Object(members, key)) => members.push((key.take().ok_or(Undecidable::UnrepresentableValue)?, finished)),
            None => return Ok(finished),
        }
    }
    Err(Undecidable::UnrepresentableValue)
}

#[cfg(test)]
mod tests {
    use crate::{
        compacted::{Compacted, ProcessorCompacted},
        literal_compaction::literal_tree,
    };
    use andromeda_json_literal::{JsonLiteral, processor_json::read_processor_json};

    /// The tree the processor's own reading of `literal` gives.
    fn processor_tree(literal: &JsonLiteral) -> Compacted<'static> {
        read_processor_json(literal.to_processor_json().expect("the processor reads the literal"), &mut ProcessorCompacted)
    }

    /// Every number keeps its spelling, every string is unescaped and every
    /// object's members are put in the order of their names, as the tree of
    /// the processor's reading holds them.
    #[test]
    fn a_literal_reads_into_the_tree_the_processor_reading_gives() {
        for text in [
            "null",
            "true",
            "-0.5",
            "1E3",
            r#""a\"b\u00e9""#,
            "[]",
            "{}",
            r#"[1,[2,[3,{}]],"x",{"b":1,"a":[null,false]}]"#,
            r#"{"z":{"y":[],"x":{"d":1.25,"c":"\ud83d\ude00"}},"a":"x\\y","é":1,"A":2}"#,
        ] {
            let literal = JsonLiteral::admit(text).expect("an admitted literal");
            let tree = literal_tree(&literal).expect("the literal reads");
            pretty_assertions::assert_eq!(
                sonic_rs::to_string(&tree).expect("the tree writes"),
                sonic_rs::to_string(&processor_tree(&literal)).expect("the tree writes"),
                "{text}"
            );
            pretty_assertions::assert_eq!(format!("{tree:?}"), format!("{:?}", processor_tree(&literal)), "{text}");
        }
    }
}
