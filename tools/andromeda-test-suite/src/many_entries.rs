//! Text of entities and attribute fragments whose one member holds millions of entries: the members the entity value
//! limit counts by the entries they hold (`object`, `objectList`, `vocab`, `languageMap`, `scope`), and the value
//! members written under a term of the body `@context` that redefines their core term; and text of the other request
//! bodies whose one member holds millions of numbers under such a term.

use strum::EnumIter;

/// The member of an entity that holds the entries.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum ManyEntries {
    /// The `value` of a `Property`, one number per entry.
    Numbers,
    /// The `object` of a `Relationship`, one URN per entry.
    Targets,
    /// The `objectList` of a `ListRelationship`, one URN per entry.
    ObjectList,
    /// The `vocab` of a `VocabProperty`, one term per entry.
    Terms,
    /// The `languageMap` of a `LanguageProperty` holding one tag with an array of strings.
    Strings,
    /// The `languageMap` of a `LanguageProperty` holding one string per tag.
    Tags,
    /// The `scope` of the entity, one path per entry.
    Scopes,
}

impl ManyEntries {
    /// The text of the attribute that holds `count` entries, `None` for the entity `scope`, which is no attribute.
    #[must_use]
    pub fn attribute(self, count: usize) -> Option<String> {
        match self {
            ManyEntries::Numbers => Some(attribute_text("Property", "value", &numbers(count))),
            ManyEntries::Targets => Some(attribute_text("Relationship", "object", &urns(count))),
            ManyEntries::ObjectList => Some(attribute_text("ListRelationship", "objectList", &urns(count))),
            ManyEntries::Terms => Some(attribute_text("VocabProperty", "vocab", &terms(count))),
            ManyEntries::Strings => Some(attribute_text("LanguageProperty", "languageMap", &tagged_strings(count))),
            ManyEntries::Tags => Some(attribute_text(
                "LanguageProperty",
                "languageMap",
                &format!("{{{}}}", entries(count, |number| format!(r#""x-{number}":"s""#))),
            )),
            ManyEntries::Scopes => None,
        }
    }

    /// The text of the members of an entity fragment (the body of a merge, an update or an append) that hold `count`
    /// entries, the attribute named `member` for the attributes.
    #[must_use]
    pub fn fragment(self, member: &str, count: usize) -> String {
        match self.attribute(count) {
            Some(attribute) => member_text(member, &attribute),
            None => format!(r#"{{"scope":[{}]}}"#, scopes(count)),
        }
    }

    /// The text of an entity of `id` and `entity_type` whose one member holds `count` entries, the attribute named
    /// `member` for the attributes.
    #[must_use]
    pub fn entity(self, id: &str, entity_type: &str, member: &str, count: usize) -> String {
        entity_text(id, entity_type, &self.fragment(member, count))
    }

    /// [`ManyEntries::entity`] under [`DECLINING_CONTEXT`], with [`DECLINING_ATTRIBUTE`] written before every other
    /// member, so the typed expansion declines the request before it counts the entries.
    #[must_use]
    pub fn declined_entity(self, id: &str, entity_type: &str, member: &str, count: usize) -> String {
        declined(DECLINING_CONTEXT, &self.entity(id, entity_type, member, count))
    }

    /// [`ManyEntries::fragment`] under [`DECLINING_CONTEXT`], with [`DECLINING_ATTRIBUTE`] written before the member
    /// that holds the entries.
    #[must_use]
    pub fn declined_fragment(self, member: &str, count: usize) -> String {
        declined(DECLINING_CONTEXT, &self.fragment(member, count))
    }
}

/// A value member of millions of entries written under a term of the body `@context` that defines the member's core
/// term with another type mapping, container or direction. JSON-LD 1.1 expansion reads a value under the definition of
/// the term it is written with, so the request reader holds the member as written for the JSON-LD processor.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum HeldEntries {
    /// The `value` of a `Property` under a term for `hasValue` with a `@list` container, one number per entry.
    Numbers,
    /// The `valueList` of a `ListProperty` under a term for `hasValueList` typed `@vocab`, one number per entry.
    ValueList,
    /// The `object` of a `Relationship` under a term for `hasObject` typed `@vocab`, one URN per entry.
    Targets,
    /// The `objectList` of a `ListRelationship` under a term for `hasObjectList` typed `@id`, one entry written
    /// normalized per entry.
    ObjectList,
    /// The `vocab` of a `VocabProperty` under a term for `hasVocab` typed `@id`, one term per entry.
    Terms,
    /// The `languageMap` of a `LanguageProperty` under a term for `hasLanguageMap` with a base direction, one tag with
    /// an array of strings.
    Strings,
}

impl HeldEntries {
    /// The term the member is written under and the text of its definition.
    const fn term(self) -> (&'static str, &'static str) {
        match self {
            HeldEntries::Numbers => ("heldValue", r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasValue","@container":"@list"}"#),
            HeldEntries::ValueList => (
                "heldValueList",
                r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasValueList","@container":"@list","@type":"@vocab"}"#,
            ),
            HeldEntries::Targets => ("heldObject", r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasObject","@type":"@vocab"}"#),
            HeldEntries::ObjectList => (
                "heldObjectList",
                r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasObjectList","@container":"@list","@type":"@id"}"#,
            ),
            HeldEntries::Terms => ("heldVocab", r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasVocab","@type":"@id"}"#),
            HeldEntries::Strings => (
                "heldLanguageMap",
                r#"{"@id":"https://uri.etsi.org/ngsi-ld/hasLanguageMap","@container":"@language","@direction":"ltr"}"#,
            ),
        }
    }

    /// The body `@context` defining the term the member is written under.
    #[must_use]
    pub fn context(self) -> String {
        let (term, definition) = self.term();
        format!(r#"[{{"{term}":{definition}}}]"#)
    }

    /// The entries the member holds when it expands to `values` values of the entity value budget: one per entry,
    /// and one more for the list of a `value` under a `@list` term, a `valueList` and an `objectList`, and for the map
    /// of a `languageMap`.
    #[must_use]
    pub const fn entries_for(self, values: u64) -> u64 {
        match self {
            HeldEntries::Numbers | HeldEntries::ValueList | HeldEntries::ObjectList | HeldEntries::Strings => values.saturating_sub(1),
            HeldEntries::Targets | HeldEntries::Terms => values,
        }
    }

    /// The text of the attribute whose member, written under the term, holds `count` entries.
    #[must_use]
    pub fn attribute(self, count: usize) -> String {
        let (term, _definition) = self.term();
        match self {
            HeldEntries::Numbers => attribute_text("Property", term, &numbers(count)),
            HeldEntries::ValueList => attribute_text("ListProperty", term, &numbers(count)),
            HeldEntries::Targets => attribute_text("Relationship", term, &urns(count)),
            HeldEntries::ObjectList => attribute_text(
                "ListRelationship",
                term,
                &format!("[{}]", entries(count, |number| format!(r#"{{"object":"urn:ngsi-ld:Target:{number}"}}"#))),
            ),
            HeldEntries::Terms => attribute_text("VocabProperty", term, &terms(count)),
            HeldEntries::Strings => attribute_text("LanguageProperty", term, &tagged_strings(count)),
        }
    }

    /// The text of an entity fragment (the body of a merge) whose attribute `member` holds `count` entries under the
    /// term, under the body `@context` defining it.
    #[must_use]
    pub fn fragment(self, member: &str, count: usize) -> String {
        with_context(&self.context(), &member_text(member, &self.attribute(count)))
    }

    /// The text of an entity of `id` and `entity_type` whose attribute `member` holds `count` entries under the term,
    /// under the body `@context` defining it.
    #[must_use]
    pub fn entity(self, id: &str, entity_type: &str, member: &str, count: usize) -> String {
        with_context(&self.context(), &entity_text(id, entity_type, &member_text(member, &self.attribute(count))))
    }
}

/// An entity-level `GeoProperty` written under a term of the body `@context` that defines its core term typed `@id`,
/// whose sub-attribute `note` holds millions of numbers. The request reader holds the attribute as written at the top
/// of the entity for the JSON-LD processor.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum HeldGeometryAttribute {
    /// `location`, under the term `heldLocation`.
    Location,
    /// `observationSpace`, under the term `heldObservationSpace`.
    ObservationSpace,
    /// `operationSpace`, under the term `heldOperationSpace`.
    OperationSpace,
}

impl HeldGeometryAttribute {
    /// The term the attribute is written under and the IRI of the core term it redefines.
    const fn term(self) -> (&'static str, &'static str) {
        match self {
            HeldGeometryAttribute::Location => ("heldLocation", "https://uri.etsi.org/ngsi-ld/location"),
            HeldGeometryAttribute::ObservationSpace => ("heldObservationSpace", "https://uri.etsi.org/ngsi-ld/observationSpace"),
            HeldGeometryAttribute::OperationSpace => ("heldOperationSpace", "https://uri.etsi.org/ngsi-ld/operationSpace"),
        }
    }

    /// The body `@context` defining the term the attribute is written under.
    fn context(self) -> String {
        let (term, iri) = self.term();
        format!(r#"[{{"{term}":{{"@id":"{iri}","@type":"@id"}}}}]"#)
    }

    /// The text of an object holding the attribute under the term: a Point whose sub-attribute `note` holds the
    /// numbers `0..count`, one value each of the entity value budget, the geometry none.
    fn member(self, count: usize) -> String {
        let (term, _iri) = self.term();
        let note = attribute_text("Property", "value", &numbers(count));
        member_text(
            term,
            &format!(r#"{{"type":"GeoProperty","value":{{"type":"Point","coordinates":[0,0]}},"note":{note}}}"#),
        )
    }

    /// The text of an entity of `id` and `entity_type` holding the attribute, whose sub-attribute holds `count`
    /// numbers, under the body `@context` defining its term.
    #[must_use]
    pub fn entity(self, id: &str, entity_type: &str, count: usize) -> String {
        with_context(&self.context(), &entity_text(id, entity_type, &self.member(count)))
    }

    /// The text of an entity fragment (the body of a merge) holding the attribute, whose sub-attribute holds `count`
    /// numbers, under the body `@context` defining its term.
    #[must_use]
    pub fn fragment(self, count: usize) -> String {
        with_context(&self.context(), &self.member(count))
    }
}

/// A body `@context` that aliases `@nest` as `nesting`. It declares no JSON-LD Scoped Context, which a user `@context`
/// shall not contain (ETSI GS CIM 009 v1.9.1 clause 5.5.7), and the typed expansion does not model `@nest`, so a
/// request that writes the alias is expanded by the JSON-LD processor.
pub const DECLINING_CONTEXT: &str = r#"[{"nesting":"@nest"}]"#;

/// An attribute whose structured value nests its one member under the `@nest` alias of [`DECLINING_CONTEXT`]; the
/// JSON-LD 1.1 expansion algorithm folds the nested member into the value.
pub const DECLINING_ATTRIBUTE: &str = r#""nestedProbe":{"type":"Property","value":{"nesting":{"level":1}}}"#;

/// The values [`DECLINING_ATTRIBUTE`] adds to the entity value budget: the attribute, its instance and its `type`, the
/// structured value and its one number.
pub const DECLINING_ATTRIBUTE_VALUES: u64 = 5;

/// [`DECLINING_CONTEXT`] with the term `literal` typed `@json`, whose value the JSON-LD 1.1 expansion algorithm keeps as
/// one JSON literal.
pub const LITERAL_DECLINING_CONTEXT: &str = r#"[{"nesting":"@nest","literal":{"@id":"https://example.org/ngsi-ld/literal","@type":"@json"}}]"#;

/// The text of an entity of `id` and `entity_type` under [`LITERAL_DECLINING_CONTEXT`], with [`DECLINING_ATTRIBUTE`]
/// written before an attribute `member` whose structured Property value holds `count` numbers under the term `literal`,
/// as one JSON literal.
#[must_use]
pub fn declined_literal_entity(id: &str, entity_type: &str, member: &str, count: usize) -> String {
    let numbers = numbers(count);
    declined(
        LITERAL_DECLINING_CONTEXT,
        &format!(r#"{{"id":"{id}","type":"{entity_type}","{member}":{{"type":"Property","value":{{"literal":{numbers}}}}}}}"#),
    )
}

/// `text`, a JSON object, under the body `@context` `context` with [`DECLINING_ATTRIBUTE`] written before its members.
fn declined(context: &str, text: &str) -> String {
    with_context(context, &format!("{{{DECLINING_ATTRIBUTE},{}", text.trim_start_matches('{')))
}

/// [`DECLINING_CONTEXT`] with the term `lists` given a `@list` container: every array under it is a list of its own.
const LIST_DECLINING_CONTEXT: &str = r#"[{"nesting":"@nest","lists":{"@id":"https://example.org/ngsi-ld/lists","@container":"@list"}}]"#;

/// Where a Property value the typed expansion declines for the `@nest` alias holds its empty arrays under the `@list`
/// term `lists`, each a list the entity value budget counts once.
#[derive(Clone, Copy, Debug, Eq, PartialEq, EnumIter)]
pub enum DeclinedLists {
    /// Beside the nested member, at the top of the value.
    Top,
    /// In an object below the top of the value.
    Nested,
}

impl DeclinedLists {
    /// The values the Property counts beside its empty arrays: the value object, the nested object and its number,
    /// the list holding the arrays, and below the top the object holding that list.
    #[must_use]
    pub const fn values_beside_lists(self) -> u64 {
        match self {
            DeclinedLists::Top => 4,
            DeclinedLists::Nested => 5,
        }
    }

    /// The text of the Property whose value holds `count` empty arrays.
    fn attribute(self, count: usize) -> String {
        let lists = format!(r#""lists":[{}]"#, entries(count, |_| "[]".to_owned()));
        let value = match self {
            DeclinedLists::Top => format!(r#"{{"nesting":{{"b":1}},{lists}}}"#),
            DeclinedLists::Nested => format!(r#"{{"nesting":{{"b":1}},"deep":{{{lists}}}}}"#),
        };
        attribute_text("Property", "value", &value)
    }

    /// The text of an entity of `id` and `entity_type` whose Property `member` holds `count` empty arrays.
    #[must_use]
    pub fn entity(self, id: &str, entity_type: &str, member: &str, count: usize) -> String {
        with_context(
            LIST_DECLINING_CONTEXT,
            &entity_text(id, entity_type, &member_text(member, &self.attribute(count))),
        )
    }

    /// The text of an entity fragment (the body of a merge) whose Property `member` holds `count` empty arrays.
    #[must_use]
    pub fn fragment(self, member: &str, count: usize) -> String {
        with_context(LIST_DECLINING_CONTEXT, &member_text(member, &self.attribute(count)))
    }

    /// The text of a bare attribute fragment (the body of a Partial Attribute Update) holding `count` empty arrays.
    #[must_use]
    pub fn attribute_fragment(self, count: usize) -> String {
        with_context(LIST_DECLINING_CONTEXT, &self.attribute(count))
    }
}

/// The text of a request body other than an entity: the members `members` writes, comma separated (possibly none),
/// and the member `held`, written under a term the body `@context` defines for the core term `core` with a `@list`
/// container, holding the numbers `0..count`. The request reader has the JSON-LD processor read a member under a term
/// that redefines a core term before such a body is decoded, and counts the member's values against the entity value
/// budget first: one per number.
#[must_use]
pub fn held_list_body(core: &str, members: &str, count: usize) -> String {
    let context = format!(r#"[{{"held":{{"@id":"https://uri.etsi.org/ngsi-ld/{core}","@container":"@list"}}}}]"#);
    let separator = if members.is_empty() { "" } else { "," };
    with_context(&context, &format!(r#"{{{members}{separator}"held":{}}}"#, numbers(count)))
}

/// `text`, a JSON object, under the body `@context` `context`.
pub(crate) fn with_context(context: &str, text: &str) -> String {
    format!(r#"{{"@context":{context},{}"#, text.trim_start_matches('{'))
}

/// The text of an entity of `id` and `entity_type` holding the members of `fragment`, a JSON object.
pub(crate) fn entity_text(id: &str, entity_type: &str, fragment: &str) -> String {
    format!(r#"{{"id":"{id}","type":"{entity_type}",{}"#, fragment.trim_start_matches('{'))
}

/// The text of an object holding `attribute` as its member `member`.
pub(crate) fn member_text(member: &str, attribute: &str) -> String {
    format!(r#"{{"{member}":{attribute}}}"#)
}

/// The text of an attribute instance of `family` whose value member is written as `key` and holds `value`.
fn attribute_text(family: &str, key: &str, value: &str) -> String {
    format!(r#"{{"type":"{family}","{key}":{value}}}"#)
}

/// A JSON array of the numbers `0..count`.
pub(crate) fn numbers(count: usize) -> String {
    format!("[{}]", entries(count, |number| number.to_string()))
}

/// A JSON array of `count` URNs.
fn urns(count: usize) -> String {
    format!("[{}]", entries(count, |number| format!(r#""urn:ngsi-ld:Target:{number}""#)))
}

/// A JSON array of `count` terms.
fn terms(count: usize) -> String {
    format!("[{}]", entries(count, |number| format!(r#""term{number}""#)))
}

/// A language map holding `count` strings under one tag.
fn tagged_strings(count: usize) -> String {
    format!(r#"{{"en":[{}]}}"#, entries(count, |_| r#""s""#.to_owned()))
}

/// `count` distinct scope paths written as the entries of a JSON array.
fn scopes(count: usize) -> String {
    entries(count, |number| format!(r#""/s{number}""#))
}

/// The entries `entry` writes for `0..count`, separated by commas.
fn entries(count: usize, entry: impl Fn(usize) -> String) -> String {
    (0..count).map(entry).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use crate::many_entries::{
        DECLINING_CONTEXT,
        DeclinedLists,
        HeldEntries,
        HeldGeometryAttribute,
        LITERAL_DECLINING_CONTEXT,
        ManyEntries,
        declined_literal_entity,
        held_list_body,
    };
    use googletest::prelude::*;
    use sonic_rs::{Array, JsonContainerTrait, JsonValueTrait, Object, Value};
    use strum::IntoEnumIterator;

    #[gtest]
    fn a_held_geometry_attribute_is_written_under_its_term_with_the_numbers_in_its_sub_attribute() -> Result<()> {
        for attribute in HeldGeometryAttribute::iter() {
            let entity: Value = sonic_rs::from_str(&attribute.entity("urn:ngsi-ld:Probe:1", "Probe", 3))?;
            let (term, iri) = attribute.term();
            let held = entity.get(term);
            expect_that!(
                held.and_then(|held| held.get("type")).and_then(Value::as_str),
                some(eq("GeoProperty")),
                "{attribute:?}"
            );
            let note = held.and_then(|held| held.get("note")).and_then(|note| note.get("value"));
            expect_that!(note.and_then(Value::as_array).map(Array::len), some(eq(3)), "{attribute:?}");
            let defined = entity.get("@context").and_then(|context| context.get(0)).and_then(|context| context.get(term));
            expect_that!(defined.and_then(|term| term.get("@id")).and_then(Value::as_str), some(eq(iri)), "{attribute:?}");
            let fragment: Value = sonic_rs::from_str(&attribute.fragment(3))?;
            expect_that!(fragment.as_object().map(Object::len), some(eq(2)), "{attribute:?}");
        }
        Ok(())
    }

    #[gtest]
    fn declined_lists_are_written_under_the_list_term_at_their_depth() -> Result<()> {
        for lists in DeclinedLists::iter() {
            let entity: Value = sonic_rs::from_str(&lists.entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3))?;
            let value = entity.get("m").and_then(|attribute| attribute.get("value"));
            let holder = match lists {
                DeclinedLists::Top => value,
                DeclinedLists::Nested => value.and_then(|value| value.get("deep")),
            };
            expect_that!(
                holder.and_then(|holder| holder.get("lists")).and_then(Value::as_array).map(Array::len),
                some(eq(3)),
                "{lists:?}"
            );
            let fragment: Value = sonic_rs::from_str(&lists.attribute_fragment(3))?;
            expect_that!(fragment.get("type").and_then(Value::as_str), some(eq("Property")), "{lists:?}");
        }
        Ok(())
    }

    #[gtest]
    fn a_held_list_body_holds_the_numbers_under_a_list_term_for_the_core_term_beside_its_members() -> Result<()> {
        let body: Value = sonic_rs::from_str(&held_list_body("attrs", r#""type":"Query""#, 3))?;
        expect_that!(body.get("type").and_then(Value::as_str), some(eq("Query")));
        expect_that!(body.get("held").and_then(Value::as_array).map(Array::len), some(eq(3)));
        let term = body.get("@context").and_then(|context| context.get(0)).and_then(|context| context.get("held"));
        expect_that!(
            term.and_then(|term| term.get("@id")).and_then(Value::as_str),
            some(eq("https://uri.etsi.org/ngsi-ld/attrs"))
        );
        expect_that!(term.and_then(|term| term.get("@container")).and_then(Value::as_str), some(eq("@list")));
        let bare: Value = sonic_rs::from_str(&held_list_body("expiresAt", "", 0))?;
        expect_that!(bare.as_object().map(Object::len), some(eq(2)));
        expect_that!(bare.get("held").and_then(Value::as_array).map(Array::len), some(eq(0)));
        Ok(())
    }

    #[gtest]
    fn every_member_is_written_as_json() -> Result<()> {
        for member in ManyEntries::iter() {
            let entity = member.entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3);
            let parsed: Value = sonic_rs::from_str(&entity)?;
            expect_that!(parsed.get("id").and_then(Value::as_str), some(eq("urn:ngsi-ld:Probe:1")));
            expect_that!(parsed.get("type").and_then(Value::as_str), some(eq("Probe")));
            let fragment: Value = sonic_rs::from_str(&member.fragment("m", 3))?;
            expect_that!(fragment.as_object().map(Object::len), some(eq(1)));
        }
        Ok(())
    }

    #[gtest]
    fn a_held_member_is_written_under_the_term_its_body_context_defines_for_its_core_term() -> Result<()> {
        for (member, core, family) in [
            (HeldEntries::Numbers, "hasValue", "Property"),
            (HeldEntries::ValueList, "hasValueList", "ListProperty"),
            (HeldEntries::Targets, "hasObject", "Relationship"),
            (HeldEntries::ObjectList, "hasObjectList", "ListRelationship"),
            (HeldEntries::Terms, "hasVocab", "VocabProperty"),
            (HeldEntries::Strings, "hasLanguageMap", "LanguageProperty"),
        ] {
            let entity: Value = sonic_rs::from_str(&member.entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3))?;
            let definitions = entity.pointer(&sonic_rs::pointer!["@context", 0]).and_then(Value::as_object).or_fail()?;
            verify_that!(definitions.len(), eq(1))?;
            let (term, definition) = definitions.iter().next().or_fail()?;
            expect_that!(
                definition.get("@id").and_then(Value::as_str),
                some(eq(format!("https://uri.etsi.org/ngsi-ld/{core}").as_str())),
                "{member:?}"
            );
            expect_that!(
                entity.pointer(&sonic_rs::pointer!["m", "type"]).and_then(Value::as_str),
                some(eq(family)),
                "{member:?}"
            );
            let held = entity.pointer(&sonic_rs::pointer!["m", term]).or_fail()?;
            let entries = held
                .as_array()
                .map_or_else(|| held.get("en").and_then(Value::as_array).map(Array::len), |entries| Some(entries.len()));
            expect_that!(entries, some(eq(3)), "{member:?}");
            let fragment: Value = sonic_rs::from_str(&member.fragment("m", 3))?;
            expect_that!(fragment.get("@context"), eq(entity.get("@context")), "{member:?}");
            expect_that!(fragment.get("m"), eq(entity.get("m")), "{member:?}");
        }
        Ok(())
    }

    #[gtest]
    fn a_held_member_holds_one_entry_fewer_than_its_values_where_its_list_or_map_counts() -> Result<()> {
        expect_that!(HeldEntries::Numbers.entries_for(10), eq(9));
        expect_that!(HeldEntries::ValueList.entries_for(10), eq(9));
        expect_that!(HeldEntries::ObjectList.entries_for(10), eq(9));
        expect_that!(HeldEntries::Strings.entries_for(10), eq(9));
        expect_that!(HeldEntries::Targets.entries_for(10), eq(10));
        verify_that!(HeldEntries::Terms.entries_for(10), eq(10))
    }

    #[gtest]
    fn a_declined_entity_writes_the_nest_alias_before_the_member_that_holds_the_entries() -> Result<()> {
        let text = ManyEntries::Numbers.declined_entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3);
        let entity: Value = sonic_rs::from_str(&text)?;
        verify_that!(
            entity.pointer(&sonic_rs::pointer!["@context", 0, "nesting"]).and_then(Value::as_str),
            some(eq("@nest"))
        )?;
        verify_that!(
            entity
                .pointer(&sonic_rs::pointer!["nestedProbe", "value", "nesting", "level"])
                .and_then(Value::as_u64),
            some(eq(1))
        )?;
        verify_that!(
            entity.pointer(&sonic_rs::pointer!["m", "value"]).and_then(Value::as_array).map(Array::len),
            some(eq(3))
        )?;
        verify_that!(text.find(r#""nestedProbe""#) < text.find(r#""m""#), eq(true))?;
        let fragment_text = ManyEntries::Targets.declined_fragment("m", 2);
        let fragment: Value = sonic_rs::from_str(&fragment_text)?;
        verify_that!(
            fragment.pointer(&sonic_rs::pointer!["m", "object"]).and_then(Value::as_array).map(Array::len),
            some(eq(2))
        )?;
        verify_that!(fragment_text.find(r#""nestedProbe""#) < fragment_text.find(r#""m""#), eq(true))
    }

    #[gtest]
    fn a_declined_literal_entity_holds_the_numbers_under_the_json_term_after_the_nest_alias() -> Result<()> {
        let text = declined_literal_entity("urn:ngsi-ld:Probe:1", "Probe", "m", 3);
        let entity: Value = sonic_rs::from_str(&text)?;
        verify_that!(
            entity.pointer(&sonic_rs::pointer!["@context", 0, "nesting"]).and_then(Value::as_str),
            some(eq("@nest"))
        )?;
        verify_that!(
            entity.pointer(&sonic_rs::pointer!["@context", 0, "literal", "@type"]).and_then(Value::as_str),
            some(eq("@json"))
        )?;
        verify_that!(
            entity
                .pointer(&sonic_rs::pointer!["m", "value", "literal"])
                .and_then(Value::as_array)
                .map(Array::len),
            some(eq(3))
        )?;
        verify_that!(text.find(r#""nestedProbe""#) < text.find(r#""m""#), eq(true))
    }

    #[gtest]
    fn the_declining_contexts_declare_no_scoped_context() -> Result<()> {
        for text in [DECLINING_CONTEXT, LITERAL_DECLINING_CONTEXT] {
            let context: Value = sonic_rs::from_str(text)?;
            let definitions = context.pointer(&sonic_rs::pointer![0]).and_then(Value::as_object).or_fail()?;
            verify_that!(
                definitions
                    .iter()
                    .filter_map(|(_, definition)| definition.as_object())
                    .any(|definition| definition.contains_key(&"@context")),
                eq(false)
            )?;
        }
        Ok(())
    }

    #[gtest]
    fn a_relationship_holds_the_asked_number_of_targets() -> Result<()> {
        let attribute: Value = sonic_rs::from_str(&ManyEntries::Targets.attribute(4).or_fail()?)?;
        verify_that!(attribute.get("object").and_then(Value::as_array).map(Array::len), some(eq(4)))
    }

    #[gtest]
    fn a_language_map_of_tags_holds_one_string_per_tag() -> Result<()> {
        let attribute: Value = sonic_rs::from_str(&ManyEntries::Tags.attribute(5).or_fail()?)?;
        verify_that!(attribute.get("languageMap").and_then(Value::as_object).map(Object::len), some(eq(5)))
    }

    #[gtest]
    fn the_scope_is_no_attribute_and_holds_distinct_paths() -> Result<()> {
        expect_that!(ManyEntries::Scopes.attribute(2), none());
        let fragment: Value = sonic_rs::from_str(&ManyEntries::Scopes.fragment("m", 3))?;
        verify_that!(
            fragment
                .get("scope")
                .and_then(Value::as_array)
                .map(|scopes| scopes.iter().filter_map(Value::as_str).collect::<Vec<_>>()),
            some(elements_are![eq(&"/s0"), eq(&"/s1"), eq(&"/s2")])
        )
    }
}
