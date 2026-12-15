//! A string written bare or as a value object, where an NGSI-LD String
//! stands under a term with no type mapping.
//!
//! The Core `@context` defines `unitCode`, `scope` and `value`
//! (`ngsi-ld:hasValue`) with no type mapping, and sets no default language or
//! base direction. Under a `@context` that sets a default `@language` or
//! `@direction`, a bare string under such a term expands tagged, so JSON-LD 1.1
//! API Value Compaction (section 6.3.2) writes an untagged string as a value
//! object, `{"@value": "CEL"}`, and a client may write either form. Both forms
//! hold the same NGSI-LD String (Table 5.2.5-1): a language or a direction is
//! no part of it. A reader takes the text alike from either form and reports
//! the form it met, for a reader of a value, which keeps it, to tell them
//! apart.
//!
//! A value object is an object holding `@value` (JSON-LD 1.1 section 9.5).
//! One standing for a string holds a string there, and may hold a `@language`
//! string and a `@direction` of `ltr` or `rtl` beside it; any other member is
//! refused. An object holding no `@value` is no value object, and is left to
//! whatever else its reader admits. The members are read under the names the
//! node hands them up with, so a member written under a term the context
//! aliases to a keyword is read as that keyword.

use crate::compact_node::{CompactNode, NodeShape, compact_member_name::CompactMemberName};
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::is_ngsi_ld_null};
use derive_more::{AsRef, Display};
use std::borrow::Cow;
use thiserror::Error;

/// The two base directions a value object's `@direction` names (JSON-LD 1.1
/// section 4.2.4.1).
const DIRECTIONS: [&str; 2] = ["ltr", "rtl"];

/// How a string member is written.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum StringForm {
    /// The bare JSON string.
    #[default]
    Bare,
    /// A value object holding the string under `@value`.
    ValueObject,
}

/// A string member's text, and the form it is written in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StringLiteral<'n> {
    /// The string, unescaped; for a value object, the text of its `@value`.
    pub text: Cow<'n, str>,
    /// How the string is written.
    pub form: StringForm,
}

/// Why a value object holds no string a string member admits.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum ValueObjectFault {
    /// `@value` holds something other than a string.
    #[error("the '@value' of the value object is not a string")]
    ValueNotAString,
    /// `@language` holds something other than a string.
    #[error("the '@language' of the value object is not a string")]
    LanguageNotAString,
    /// `@direction` holds something other than `ltr` or `rtl`.
    #[error("the '@direction' of the value object is neither 'ltr' nor 'rtl'")]
    DirectionUnknown,
    /// A member other than `@value`, `@language` and `@direction`.
    #[error("the value object holds the member '{member}', which a value object holding a string does not")]
    ForeignMember {
        /// The member, as the node names it.
        member: ForeignMember,
    },
}

/// A member a value object holds beside `@value`, `@language` and
/// `@direction`, by the name the node hands it up with. The name is a
/// client's, so it is written back escaped, and a refusal naming it stays on
/// one line whatever it holds.
#[derive(AsRef, Clone, Debug, Display, Eq, PartialEq)]
#[as_ref(str)]
#[display("{}", _0.escape_debug())]
pub struct ForeignMember(Box<str>);

/// The members of one object read so far as a value object holding a string.
///
/// Every holder of an object (a compact node, a deserializer) hands its
/// members over here one at a time, the text of a member only when
/// [`ValueObjectReading::reads_text_of`] asks for it, so one rule reads a
/// value object wherever it is met. An object holding no `@value` is no value
/// object, whatever else it holds, so a fault is reported only once `@value`
/// is known to be there.
#[derive(Debug, Default)]
pub struct ValueObjectReading<'n> {
    /// The text of `@value`, once read.
    value: Option<Cow<'n, str>>,
    /// Whether a `@value` member was met, string or not.
    holds_value: bool,
    /// The first fault met.
    fault: Option<MetFault<'n>>,
}

/// A fault met while reading a value object, held until the object is known
/// to be one.
#[derive(Debug)]
enum MetFault<'n> {
    /// A keyword member holding what the keyword does not admit.
    Keyword(ValueObjectFault),
    /// A member of another name, held by the name it was handed over with,
    /// so the object that proves to be no value object costs no copy of it.
    Foreign(Cow<'n, str>),
}

impl<'n> ValueObjectReading<'n> {
    /// Whether the text of the member named `name` decides the reading:
    /// `@value`, `@language` and `@direction`. Any other member is refused by
    /// its name alone.
    #[must_use]
    pub fn reads_text_of(name: &str) -> bool {
        ValueObjectReading::text_keyword(name).is_some()
    }

    /// The keyword `name` spells when its text decides the reading:
    /// `@value`, `@language` or `@direction`.
    #[must_use]
    pub fn text_keyword(name: &str) -> Option<&'static str> {
        [keyword::VALUE, keyword::LANGUAGE, keyword::DIRECTION]
            .into_iter()
            .find(|keyword| *keyword == name)
    }

    /// Read the member named `name`, whose text is `text` when it is a
    /// string; a member whose text the reading does not ask for is handed
    /// over with none.
    pub fn read(&mut self, name: Cow<'n, str>, text: Option<Cow<'n, str>>) {
        let fault = match name.as_ref() {
            keyword::VALUE => {
                self.holds_value = true;
                self.value = text;
                self.value.is_none().then_some(MetFault::Keyword(ValueObjectFault::ValueNotAString))
            }
            keyword::LANGUAGE => text.is_none().then_some(MetFault::Keyword(ValueObjectFault::LanguageNotAString)),
            keyword::DIRECTION => {
                (!text.is_some_and(|direction| DIRECTIONS.contains(&direction.as_ref()))).then_some(MetFault::Keyword(ValueObjectFault::DirectionUnknown))
            }
            _other => Some(MetFault::Foreign(name)),
        };
        if self.fault.is_none() {
            self.fault = fault;
        }
    }

    /// The string the object holds, `None` when it holds no `@value` and so
    /// is no value object.
    ///
    /// # Errors
    ///
    /// Returns the first [`ValueObjectFault`] of a value object holding no
    /// string a string member admits.
    pub fn finish(self) -> Result<Option<Cow<'n, str>>, ValueObjectFault> {
        if !self.holds_value {
            return Ok(None);
        }
        match (self.fault, self.value) {
            (Some(MetFault::Keyword(fault)), _) => Err(fault),
            (Some(MetFault::Foreign(member)), _) => Err(ValueObjectFault::ForeignMember {
                member: ForeignMember(Box::from(member)),
            }),
            (None, value) => value.map(Some).ok_or(ValueObjectFault::ValueNotAString),
        }
    }
}

/// The string `node` is, bare or as a value object; `None` for a node that is
/// neither a string nor a value object.
///
/// # Errors
///
/// Returns the [`ValueObjectFault`] of a value object holding no string a
/// string member admits.
pub fn string_literal<'n, N: CompactNode<'n>>(node: N) -> Result<Option<StringLiteral<'n>>, ValueObjectFault> {
    match node.walk() {
        NodeShape::String(text) => Ok(Some(StringLiteral { text, form: StringForm::Bare })),
        NodeShape::Object(members) => Ok(value_object_text(members)?.map(|text| StringLiteral {
            text,
            form: StringForm::ValueObject,
        })),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => Ok(None),
    }
}

/// Whether `node` is the NGSI-LD Null (clause 4.5.0) written as a string,
/// bare or as a value object: JSON-LD expands both to the same Null.
#[must_use]
pub fn is_null_string<'n, N: CompactNode<'n>>(node: N) -> bool {
    matches!(string_literal(node), Ok(Some(literal)) if is_ngsi_ld_null(&literal.text))
}

/// The string the members of an object hold as a value object; `None` when
/// they hold no `@value`. Only the members [`ValueObjectReading`] asks the
/// text of are looked into.
///
/// # Errors
///
/// As [`string_literal`].
pub fn value_object_text<'n, N: CompactNode<'n>>(
    members: impl IntoIterator<Item = (CompactMemberName<'n>, N)>,
) -> Result<Option<Cow<'n, str>>, ValueObjectFault> {
    let mut reading = ValueObjectReading::default();
    for (name, member) in members {
        let text = if ValueObjectReading::reads_text_of(&name) { member.text() } else { None };
        reading.read(name.into_text(), text);
    }
    reading.finish()
}

#[cfg(test)]
mod tests {
    use crate::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
        string_literal::{StringForm, StringLiteral, ValueObjectFault, is_null_string, string_literal},
    };
    use andromeda_json_literal::piece::JsonPiece;
    use sonic_rs::{Value, json};
    use std::borrow::Cow;

    /// The text of `value` as raw JSON.
    fn raw(value: &Value) -> String {
        sonic_rs::to_string(value).expect("the fixture is JSON")
    }

    /// What `value` reads as, read through the keyword spellings alone.
    fn read(value: &Value) -> Result<Option<StringLiteral<'static>>, ValueObjectFault> {
        let text = raw(value);
        string_literal(ContextReading::keyword_spellings().read(JsonPiece::new(&text))).map(|literal| {
            literal.map(|literal| StringLiteral {
                text: Cow::Owned(literal.text.into_owned()),
                form: literal.form,
            })
        })
    }

    /// The literal holding `text` in `form`.
    fn literal(text: &str, form: StringForm) -> StringLiteral<'static> {
        StringLiteral {
            text: Cow::Owned(text.to_owned()),
            form,
        }
    }

    #[test]
    fn a_bare_string_reads_as_its_text_in_the_bare_form() {
        pretty_assertions::assert_eq!(read(&json!("CEL")), Ok(Some(literal("CEL", StringForm::Bare))));
    }

    /// JSON-LD 1.1 API section 6.3.2: under a default language, compaction
    /// writes an untagged string as `{"@value": ...}`.
    #[test]
    fn a_value_object_reads_as_the_text_of_its_value() {
        pretty_assertions::assert_eq!(read(&json!({"@value": "CEL"})), Ok(Some(literal("CEL", StringForm::ValueObject))));
    }

    /// JSON-LD 1.1 section 9.5: a value object holding a string may carry a
    /// language and a base direction beside it.
    #[test]
    fn a_value_object_with_a_language_and_a_direction_reads_as_its_text() {
        for value in [
            json!({"@value": "CEL", "@language": "fr"}),
            json!({"@value": "CEL", "@direction": "rtl"}),
            json!({"@language": "ar", "@direction": "ltr", "@value": "CEL"}),
        ] {
            pretty_assertions::assert_eq!(read(&value), Ok(Some(literal("CEL", StringForm::ValueObject))), "{value}");
        }
    }

    /// An object holding no `@value` is no value object, so its reader
    /// decides what it is.
    #[test]
    fn a_node_that_is_neither_a_string_nor_a_value_object_reads_as_none() {
        for value in [
            json!(1),
            json!(null),
            json!(true),
            json!(["CEL"]),
            json!({"code": "CEL"}),
            json!({"@language": "fr"}),
        ] {
            pretty_assertions::assert_eq!(read(&value), Ok(None), "{value}");
        }
    }

    #[test]
    fn a_value_object_holding_no_string_is_refused() {
        for value in [json!({"@value": 5}), json!({"@value": null}), json!({"@value": ["CEL"]})] {
            pretty_assertions::assert_eq!(read(&value), Err(ValueObjectFault::ValueNotAString), "{value}");
        }
    }

    #[test]
    fn a_language_that_is_not_a_string_is_refused() {
        pretty_assertions::assert_eq!(read(&json!({"@value": "CEL", "@language": 5})), Err(ValueObjectFault::LanguageNotAString));
    }

    /// JSON-LD 1.1 section 4.2.4.1 names `ltr` and `rtl` alone.
    #[test]
    fn a_direction_other_than_ltr_or_rtl_is_refused() {
        for direction in [json!("up"), json!(null), json!("LTR")] {
            pretty_assertions::assert_eq!(
                read(&json!({"@value": "CEL", "@direction": direction})),
                Err(ValueObjectFault::DirectionUnknown),
                "{direction}"
            );
        }
    }

    /// A typed or indexed value object is no NGSI-LD String, and a member of
    /// any other name is no member of a value object. The member is named as
    /// the reading hands it up, `@type` as the `type` of clause 4.4.
    #[test]
    fn a_value_object_holding_another_member_is_refused_naming_it() {
        for (value, member) in [
            (json!({"@value": "CEL", "@type": "https://example.org/Unit"}), "type"),
            (json!({"@value": "CEL", "@index": "a"}), "@index"),
            (json!({"code": 1, "@value": "CEL"}), "code"),
        ] {
            let refused = read(&value);
            assert!(
                matches!(&refused, Err(ValueObjectFault::ForeignMember { member: named }) if named.as_ref() == member),
                "{value}: {refused:?}"
            );
        }
    }

    /// Clause 4.5.0: the Null is the string, in either form a string takes;
    /// a value object holding another string, or a JSON literal of the
    /// Null, is not.
    #[test]
    fn the_null_reads_as_the_null_in_either_form() {
        for value in [
            json!("urn:ngsi-ld:null"),
            json!({"@value": "urn:ngsi-ld:null"}),
            json!({"@value": "urn:ngsi-ld:null", "@language": "fr"}),
        ] {
            let text = raw(&value);
            assert!(is_null_string(ContextReading::keyword_spellings().read(JsonPiece::new(&text))), "{value}");
        }
        for value in [
            json!({"@value": "urn:x"}),
            json!({"@value": "urn:ngsi-ld:null", "@type": "@json"}),
            json!(["urn:ngsi-ld:null"]),
        ] {
            let text = raw(&value);
            assert!(!is_null_string(ContextReading::keyword_spellings().read(JsonPiece::new(&text))), "{value}");
        }
    }

    /// JSON-LD 1.1 section 4.1.6: a term aliasing a keyword is that keyword
    /// wherever it is used.
    #[test]
    fn a_member_under_an_alias_of_value_reads_as_value() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("val", "@value");
        aliases.alias("lng", "@language");
        let none = ContainerTerms::none();
        let text = raw(&json!({"val": "CEL", "lng": "fr"}));
        let read = string_literal(ContextReading::new(&aliases, &none).read(JsonPiece::new(&text)));
        pretty_assertions::assert_eq!(
            read,
            Ok(Some(StringLiteral {
                text: Cow::Borrowed("CEL"),
                form: StringForm::ValueObject
            }))
        );
    }
}
