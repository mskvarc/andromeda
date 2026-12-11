//! The compact `scope` member of an Entity (ETSI GS CIM 009 clause 4.18).
//!
//! Clause 4.18 writes one Scope as a string and several as a JSON array of
//! strings, and reserves the NGSI-LD Null for a deleted Scope. The member is
//! read item by item through [`ScopeReading`], the reading the expanded
//! document, the stored entity and a reified temporal Scope already go through,
//! so a request decoded into this model meets exactly the grammar, bounds, Null
//! rule and de-duplication every other reader applies.
//!
//! The core `scope` term has no type mapping, so under a context with a
//! default `@language` or `@direction` JSON-LD compaction writes each Scope as
//! a value object (JSON-LD 1.1 API section 6.3.2), and a client may write any
//! item so. Each item is read as the string it holds, and the member keeps the
//! form each distinct Scope was first written in: written back, and expanded,
//! item by item as it was written, a mixed array expands as written too.

use crate::formed_string::FormedString;
use andromeda_ngsi_ld_entity::{
    document::slot::Slot,
    scope_refusal::ScopeRefusal,
    scope_slot::{ScopeItem, ScopeReading},
    scopes::Scopes,
};
use andromeda_ngsi_ld_lexicon::scope::path::ScopePath;
use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    string_literal::{StringForm, ValueObjectReading},
    value_budget::ValueBudget,
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{DeserializeSeed, Error as DeserializeError, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use std::{borrow::Cow, fmt};

/// The `scope` member as a compact request or response writes it: the Scopes
/// it states, or their deletion, each in the form it is written in.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopeMember {
    /// The Scopes the member states, or the deletion.
    slot: Slot<Scopes>,
    /// The form of each distinct Scope in order, or of the Null, as first
    /// written; empty when every one is a bare string.
    forms: Vec<StringForm>,
}

impl ScopeMember {
    /// The Scopes the member states, or the deletion.
    #[must_use]
    pub const fn slot(&self) -> &Slot<Scopes> {
        &self.slot
    }

    /// The form the Scope at `index`, or the Null, is written in.
    #[must_use]
    pub fn form(&self, index: usize) -> StringForm {
        self.forms.get(index).copied().unwrap_or_default()
    }

    /// Read a `scope` member, its distinct Scopes recorded against `budget`
    /// when there is one.
    #[must_use]
    pub const fn within(budget: Option<&ValueBudget>) -> ScopeMemberWithin<'_> {
        ScopeMemberWithin(budget)
    }

    /// The `scope` member `node` is, its distinct Scopes recorded against the
    /// budget of the entity the node belongs to, and a value object read
    /// under the keywords its context aliases.
    ///
    /// # Errors
    ///
    /// Returns the decoding's failure for a node that is no `scope` member.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<ScopeMember, sonic_rs::Error> {
        node.decoded_through_terms(ScopeMember::within(node.value_budget()))
    }
}

// Hand-written: clause 4.18 writes one Scope as a string and several as an
// array of strings, and each item is read as every other reader reads it the
// moment it arrives. A derived reading stages the strings of the member whole
// before any path is found, which costs the member's size again.
impl<'de> Deserialize<'de> for ScopeMember {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ScopeMember, D::Error> {
        ScopeMember::within(None).deserialize(deserializer)
    }
}

/// The items of a `scope` member read so far, beside the form each distinct
/// Scope, or the Null, was first written in.
#[derive(Debug, Default)]
struct FormedScopeReading {
    /// The items read.
    reading: ScopeReading,
    /// The form of each distinct Scope read, in order; empty while every one
    /// is bare.
    forms: Vec<StringForm>,
    /// The form the Null was written in.
    null: StringForm,
}

impl FormedScopeReading {
    /// Read one more item, the string `text` written in `form`.
    fn read(&mut self, text: &str, form: StringForm) -> Result<(), ScopeRefusal> {
        let held = self.reading.path_count();
        self.reading.read(ScopeItem::Text(text))?;
        if is_ngsi_ld_null(text) {
            self.null = form;
        } else if self.reading.path_count() > held {
            match (self.forms.is_empty(), form) {
                (true, StringForm::Bare) => {}
                (true, StringForm::ValueObject) => {
                    self.forms.resize(held, StringForm::Bare);
                    self.forms.push(form);
                }
                (false, form) => self.forms.push(form),
            }
        }
        Ok(())
    }

    /// The member the items make.
    fn finish(self) -> Result<ScopeMember, ScopeRefusal> {
        let slot = self.reading.finish()?;
        let forms = match (&slot, self.null) {
            (Slot::Set(_), _) | (Slot::Remove, StringForm::Bare) => self.forms,
            (Slot::Remove, StringForm::ValueObject) => vec![StringForm::ValueObject],
        };
        Ok(ScopeMember { slot, forms })
    }
}

/// Reads a string as one Scope and an array of strings as several, each
/// string bare or a value object holding it, and each distinct Scope recorded
/// against the budget of values the entity it belongs to may still hold. Once
/// the budget is spent the Scopes that follow are skipped, so a member of
/// millions of Scopes costs what the budget costs whatever its size.
#[derive(Debug, Clone, Copy)]
pub struct ScopeMemberWithin<'b>(Option<&'b ValueBudget>);

impl<'de> DeserializeSeed<'de> for ScopeMemberWithin<'_> {
    type Value = ScopeMember;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<ScopeMember, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ScopeMemberWithin<'_> {
    type Value = ScopeMember;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string or an array of strings, each bare or a value object holding it")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<ScopeMember, E> {
        self.only(text, StringForm::Bare)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> Result<ScopeMember, A::Error> {
        let text = value_object_item(entries)?;
        self.only(&text, StringForm::ValueObject)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<ScopeMember, A::Error> {
        let mut reading = FormedScopeReading::default();
        while self.0.is_none_or(|budget| !budget.is_spent()) {
            let held = reading.reading.path_count();
            if items.next_element_seed(ScopeElement(&mut reading))?.is_none() {
                return reading.finish().map_err(A::Error::custom);
            }
            // A repeated Scope is one Scope to the count.
            if let Some(budget) = self.0.filter(|_| reading.reading.path_count() > held) {
                budget.spend();
            }
        }
        while items.next_element::<IgnoredAny>()?.is_some() {}
        reading.finish().map_err(A::Error::custom)
    }
}

impl ScopeMemberWithin<'_> {
    /// The member of the one item `text`, written in `form`.
    fn only<E: DeserializeError>(self, text: &str, form: StringForm) -> Result<ScopeMember, E> {
        if let Some(budget) = self.0 {
            budget.spend();
        }
        let mut reading = FormedScopeReading::default();
        reading.read(text, form).map_err(E::custom)?;
        reading.finish().map_err(E::custom)
    }
}

/// One item of a `scope` array, read into the member as it is met.
struct ScopeElement<'r>(&'r mut FormedScopeReading);

impl<'de> DeserializeSeed<'de> for ScopeElement<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ScopeElement<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string, bare or a value object holding it")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<(), E> {
        self.0.read(text, StringForm::Bare).map_err(E::custom)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> Result<(), A::Error> {
        let text = value_object_item(entries)?;
        self.0.read(&text, StringForm::ValueObject).map_err(A::Error::custom)
    }
}

/// Reads one member of a value object as its text when it is a string, and
/// anything else to its end as no text, without staging the value.
struct MemberText;

impl<'de> DeserializeSeed<'de> for MemberText {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<String>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

// Hand-written: a derived untagged union stages the whole value before it
// tries a variant, so a member of any size would cost its size again before
// the budget the Scopes are read within could stop it.
impl<'de> Visitor<'de> for MemberText {
    type Value = Option<String>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<Option<String>, E> {
        Ok(Some(text.to_owned()))
    }

    fn visit_string<E: DeserializeError>(self, text: String) -> Result<Option<String>, E> {
        Ok(Some(text))
    }

    fn visit_bool<E: DeserializeError>(self, _flag: bool) -> Result<Option<String>, E> {
        Ok(None)
    }

    fn visit_i64<E: DeserializeError>(self, _number: i64) -> Result<Option<String>, E> {
        Ok(None)
    }

    fn visit_u64<E: DeserializeError>(self, _number: u64) -> Result<Option<String>, E> {
        Ok(None)
    }

    fn visit_f64<E: DeserializeError>(self, _number: f64) -> Result<Option<String>, E> {
        Ok(None)
    }

    fn visit_unit<E: DeserializeError>(self) -> Result<Option<String>, E> {
        Ok(None)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, items: A) -> Result<Option<String>, A::Error> {
        IgnoredAny.visit_seq(items).map(|_| None)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> Result<Option<String>, A::Error> {
        IgnoredAny.visit_map(entries).map(|_| None)
    }
}

/// The string the value object whose members `entries` hands over holds.
///
/// # Errors
///
/// Returns the value object's fault, and [`ScopeRefusal::NotAString`] for an
/// object holding no `@value`.
fn value_object_item<'de, A: MapAccess<'de>>(mut entries: A) -> Result<String, A::Error> {
    let mut reading = ValueObjectReading::default();
    while let Some(name) = entries.next_key::<String>()? {
        let text = if ValueObjectReading::reads_text_of(&name) {
            entries.next_value_seed(MemberText)?.map(Cow::Owned)
        } else {
            entries.next_value::<IgnoredAny>()?;
            None
        };
        reading.read(Cow::Owned(name), text);
    }
    match reading.finish().map_err(A::Error::custom)? {
        Some(text) => Ok(text.into_owned()),
        None => Err(A::Error::custom(ScopeRefusal::NotAString)),
    }
}

// Hand-written because the shape depends on the value: one Scope is written
// bare and several as an array (clause 4.18), and the deletion is the NGSI-LD
// Null; no derive chooses a representation by element count. Each string is
// written in the form it was read in.
impl Serialize for ScopeMember {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.slot {
            Slot::Set(scopes) => match scopes.as_slice() {
                [only] => FormedString::new(only.as_str(), self.form(0)).serialize(serializer),
                several => serializer.collect_seq(
                    several
                        .iter()
                        .enumerate()
                        .map(|(index, path)| FormedString::new(ScopePath::as_str(path), self.form(index))),
                ),
            },
            Slot::Remove => FormedString::new(NULL_URI.as_str(), self.form(0)).serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::scope_member::ScopeMember;
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_entity::{document::slot::Slot, scopes::Scopes};
    use andromeda_ngsi_ld_lexicon::scope::path::ScopePath;
    use andromeda_ngsi_ld_representation::{
        compact_node::context_reading::ContextReading,
        container_terms::ContainerTerms,
        core_term_aliases::CoreTermAliases,
        string_literal::StringForm,
    };
    use sonic_rs::{Value, json};

    fn member(value: &Value) -> ScopeMember {
        sonic_rs::from_value(value).expect("a scope member decodes")
    }

    fn scopes(paths: &[&str]) -> Scopes {
        Scopes::try_from_paths(paths.iter().map(|path| path.parse::<ScopePath>().expect("a valid scope path"))).expect("at least one path")
    }

    /// Clause 4.18 EXAMPLE 2 writes a Scope without its leading `/`; it reads
    /// and writes back as written.
    #[test]
    fn one_scope_reads_and_writes_bare() {
        let read = member(&json!("Madrid"));
        pretty_assertions::assert_eq!(read.slot(), &Slot::Set(scopes(&["Madrid"])));
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            json!("Madrid")
        );
    }

    /// Clause 4.18: "The value of scope is represented as a JSON array in case
    /// there is more than one Scope"; a repeated spelling is kept once.
    #[test]
    fn several_scopes_read_and_write_as_an_array_in_order() {
        let read = member(&json!(["/A", "B", "/A"]));
        pretty_assertions::assert_eq!(read.slot(), &Slot::Set(scopes(&["/A", "B"])));
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            json!(["/A", "B"])
        );
    }

    /// Clause 4.18: the NGSI-LD Null "shall be only used and only appear in
    /// case of deleted scopes".
    #[test]
    fn the_null_alone_reads_as_the_deletion() {
        let read = member(&json!("urn:ngsi-ld:null"));
        pretty_assertions::assert_eq!(read.slot(), &Slot::Remove);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            json!("urn:ngsi-ld:null")
        );
    }

    #[test]
    fn a_value_outside_the_grammar_is_refused() {
        for value in [
            json!("/A B"),
            json!([]),
            json!(["/A", "urn:ngsi-ld:null"]),
            json!([1]),
            json!({"@value": "/A B"}),
            json!({"@value": 1}),
            json!({"@value": "/A", "@type": "https://example.org/Scope"}),
            json!([{"code": "/A"}]),
            json!({"@value": ["/A"]}),
            json!({"@value": {"path": "/A"}}),
            json!([{"@value": "/A", "@language": {"tags": [["fr"]]}}]),
            json!([{"@value": "/A", "@direction": null}]),
        ] {
            assert!(sonic_rs::from_value::<ScopeMember>(&value).is_err(), "{value}");
        }
    }

    /// JSON-LD 1.1 API section 6.3.2: under a default language compaction
    /// writes each Scope as a value object, which holds the same Scope and is
    /// written back in that form.
    #[test]
    fn scopes_written_as_value_objects_read_as_their_paths_and_write_back_as_read() {
        for (value, paths) in [
            (json!({"@value": "/Madrid"}), vec!["/Madrid"]),
            (json!([{"@value": "/A"}, {"@value": "/B", "@language": "fr"}]), vec!["/A", "/B"]),
        ] {
            let read = member(&value);
            pretty_assertions::assert_eq!(read.slot(), &Slot::Set(scopes(&paths)), "{value}");
            pretty_assertions::assert_eq!(read.form(0), StringForm::ValueObject);
        }
        let written = json!([{"@value": "/A"}, {"@value": "/B"}]);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&member(&written))
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            written
        );
    }

    /// A Scope array may mix the two forms, and each item keeps its own, so
    /// the member expands item by item as written.
    #[test]
    fn a_scope_array_mixing_forms_keeps_the_form_of_each_scope() {
        let written = json!(["/A", {"@value": "/B"}, "/C", {"@value": "/A"}]);
        let read = member(&written);
        pretty_assertions::assert_eq!(read.slot(), &Slot::Set(scopes(&["/A", "/B", "/C"])));
        pretty_assertions::assert_eq!(
            [read.form(0), read.form(1), read.form(2)],
            [StringForm::Bare, StringForm::ValueObject, StringForm::Bare]
        );
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            json!(["/A", {"@value": "/B"}, "/C"])
        );
    }

    /// Clause 4.18 with JSON-LD 1.1 API section 6.3.2: the deleted Scope's
    /// Null is a string, in either form.
    #[test]
    fn the_null_as_a_value_object_reads_as_the_deletion_in_that_form() {
        let written = json!({"@value": "urn:ngsi-ld:null"});
        let read = member(&written);
        pretty_assertions::assert_eq!(read.slot(), &Slot::Remove);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&read)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("serializes"),
            written
        );
    }

    /// JSON-LD 1.1 section 4.1.6: a value object written under an alias of
    /// `@value` is read through the aliases of the node's context.
    #[test]
    fn a_scope_under_an_alias_of_value_reads_through_the_context() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("val", "@value");
        let none = ContainerTerms::none();
        let text = RawJson::validated(json!([{"val": "/A"}, "/B"]).to_string()).expect("JSON");
        let read = ScopeMember::from_node(ContextReading::new(&aliases, &none).read(text.piece())).expect("the member reads");
        pretty_assertions::assert_eq!(read.slot(), &Slot::Set(scopes(&["/A", "/B"])));
        pretty_assertions::assert_eq!([read.form(0), read.form(1)], [StringForm::ValueObject, StringForm::Bare]);
    }
}
