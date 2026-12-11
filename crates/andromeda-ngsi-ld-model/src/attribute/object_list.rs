//! The `objectList` / `previousObjectList` member (ETSI GS CIM 009 clause 5.2.37).

use crate::attribute::recorded_elements::recorded_elements;
use andromeda_ngsi_ld_lexicon::uri::Uri;
use andromeda_ngsi_ld_query::defined_token::WrittenWord;
use andromeda_ngsi_ld_representation::{core_term_aliases::CoreTermAliases, value_budget::ValueBudget};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword, ngsi_ld_null::is_ngsi_ld_null};
use derive_more::{AsRef, Deref, Display, From};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{DeserializeSeed, Error as DeserializeError, MapAccess, SeqAccess, Visitor, value::StrDeserializer},
};
use std::{borrow::Cow, fmt, slice::Iter, vec::IntoIter};
use thiserror::Error;

/// `objectList` / `previousObjectList` value as defined by clause 5.2.37.
///
/// The domain value is the ordered list of target identifiers, which is what
/// Table 5.2.37-1 calls an "Ordered array of Relationship target objects". The
/// two wire spellings clause 4.5.22 gives the member are a representation
/// decision, and both halves of it are written out below: the model is the
/// normalized representation, so that is what it serialises as, while
/// deserialisation accepts either spelling because clause 4.5.22.3 lets a
/// Context Producer write the concise one.
#[derive(Debug, Clone, Default, PartialEq, Eq, AsRef, Deref, From)]
pub struct RelationshipObjectList(pub Vec<Uri>);

/// The clause 4.5.22.2 normalized representation of the ordered targets of one
/// `objectList` value, written straight from the targets.
///
/// Clause 4.5.22.2, Mandatory: "`objectList`: a JSON representation of an
/// ordered array of Relationship Objects each consisting of a JSON object
/// containing a single Attribute with a key called `object` and its value
/// holding the Relationship's object represented by a URI." Table 5.2.37-1
/// confines the bare-string spelling to the concise form.
///
/// The clause gives the member a second right-hand side beside the ordered
/// array of Relationship Objects: "An array consisting of a single NGSI-LD Null
/// … can be used as the right-hand side of the `objectList` … as well as in
/// notifications and in temporal evolutions (for encoding a deleted
/// `ListRelationship`)." An NGSI-LD Null is not a Relationship Object, so that
/// array keeps the single-element spelling clause 4.5.0 gives it rather than
/// being wrapped as one.
///
/// The typed member below writes through it, so a query response, a
/// notification and a temporal evolution agree on which shape the member has.
/// `previousObjectList` is governed by the same rules: clause 4.5.22.2 makes
/// its representation "the same as that of `objectList`".
#[derive(Debug, Clone, Copy)]
struct NormalizedObjectList<'a, T> {
    /// The ordered targets.
    targets: &'a [T],
}

impl<'a, T: AsRef<str>> NormalizedObjectList<'a, T> {
    /// The normalized representation of `targets`.
    const fn new(targets: &'a [T]) -> NormalizedObjectList<'a, T> {
        NormalizedObjectList { targets }
    }

    /// Whether the targets encode a deletion rather than a list of
    /// Relationship Objects (clause 4.5.22.2).
    fn is_deletion_encoding(&self) -> bool {
        matches!(self.targets, [only] if is_ngsi_ld_null(only.as_ref()))
    }
}

impl<T: AsRef<str>> Serialize for NormalizedObjectList<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.is_deletion_encoding() {
            serializer.collect_seq(self.targets.iter().map(AsRef::as_ref))
        } else {
            serializer.collect_seq(self.targets.iter().map(|target| RelationshipObject { object: target.as_ref() }))
        }
    }
}

/// One Relationship Object of a normalized `objectList` (clause 4.5.22.2).
#[derive(Serialize)]
struct RelationshipObject<'a> {
    /// The Relationship's object, a URI.
    object: &'a str,
}

// Hand-written because the serialised shape is not the shape of the field and
// no derive expresses it: Table 5.2.37-1 splits the two representations:
// "In the normalized form, each array element holds a JSON object containing a
// single Attribute with a key called `object` and where the value is a valid
// URI. In the concise form, each string in the array holds a valid URI", and
// the model carries the normalized one, which the concise and simplified
// renderings are derived from at the presentation boundary. A `#[serde(into =
// ...)]` derive would express it only by cloning the whole list first.
impl Serialize for RelationshipObjectList {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        NormalizedObjectList::new(&self.0).serialize(serializer)
    }
}

// Hand-written: each entry is read in whichever spelling clause 4.5.22 gives
// it, and the list holds the targets alone.
impl<'de> Deserialize<'de> for RelationshipObjectList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RelationshipObjectList, D::Error> {
        RelationshipObjectList::within(None).deserialize(deserializer)
    }
}

impl RelationshipObjectList {
    /// Read an `objectList`, its entries recorded against `budget` when there is
    /// one.
    #[must_use]
    pub const fn within(budget: Option<&ValueBudget>) -> ObjectListWithin<'_> {
        ObjectListWithin(budget)
    }
}

/// Reads an `objectList`, its entries recorded against the budget of values the
/// entity it belongs to may still hold.
#[derive(Debug, Clone, Copy)]
pub struct ObjectListWithin<'b>(Option<&'b ValueBudget>);

impl<'de> DeserializeSeed<'de> for ObjectListWithin<'_> {
    type Value = RelationshipObjectList;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<RelationshipObjectList, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for ObjectListWithin<'_> {
    type Value = RelationshipObjectList;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an array of objectList entries")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, entries: A) -> Result<RelationshipObjectList, A::Error> {
        recorded_elements::<ObjectListEntry, A>(entries, self.0).map(|entries| RelationshipObjectList(entries.into_iter().map(|entry| entry.0).collect()))
    }
}

/// The target one entry of an `objectList` names, written as the bare URI of
/// the concise form or the Relationship Object of the normalized form (clause
/// 4.5.22.2).
struct ObjectListEntry(Uri);

// Hand-written: the entry is read by the kind of JSON it is, so the refusal of
// a target that is no URI, or of an object holding other members, is the
// refusal of the entry. A derived untagged union reports only that no spelling
// matched.
impl<'de> Deserialize<'de> for ObjectListEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ObjectListEntry, D::Error> {
        deserializer.deserialize_any(ObjectListEntryVisitor)
    }
}

/// Reads one `objectList` entry.
struct ObjectListEntryVisitor;

impl<'de> Visitor<'de> for ObjectListEntryVisitor {
    type Value = ObjectListEntry;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a relationship target URI or an {\"object\": ...} object")
    }

    fn visit_str<E: DeserializeError>(self, text: &str) -> Result<ObjectListEntry, E> {
        Uri::deserialize(StrDeserializer::<E>::new(text)).map(ObjectListEntry)
    }

    // Clause 4.5.22.2: a Relationship Object is "a JSON object containing a
    // single Attribute with a key called `object`", and Table 5.2.37-1 admits
    // no other object. A node reference, its target under `id` or `@id`, is no
    // Relationship Object, and clause 4.4 gives an entry no `id` member for
    // `@id` to stand for. The first member decides.
    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<ObjectListEntry, A::Error> {
        let target = match members.next_key::<EntryKey>()? {
            Some(EntryKey::Object) => members.next_value::<Uri>()?,
            Some(EntryKey::NodeReference) => return Err(A::Error::custom(ObjectListEntryRefusal::NodeReference)),
            Some(EntryKey::Unknown(member)) => return Err(A::Error::custom(ObjectListEntryRefusal::Unknown { member })),
            None => return Err(A::Error::custom(ObjectListEntryRefusal::Empty)),
        };
        match members.next_key::<EntryKey>()? {
            None => Ok(ObjectListEntry(target)),
            Some(beside) => Err(A::Error::custom(ObjectListEntryRefusal::Crowded { beside })),
        }
    }
}

/// The member a name written in an `objectList` entry names, read after the
/// aliases of the entry's context: an alias of `@id` arrives as `id`.
#[derive(Debug, Clone, PartialEq, Eq, Display)]
pub(crate) enum EntryKey {
    /// `object`, the target of a Relationship Object.
    #[display("'object'")]
    Object,
    /// `id` or `@id`, the target of a node reference.
    #[display("'id'")]
    NodeReference,
    /// A member no entry holds, by its Core name: as written, or `type` for
    /// the keyword spelling `@type`.
    #[display("{_0}")]
    Unknown(WrittenWord),
}

// Hand-written: the name of a member no entry holds is kept for its refusal,
// and a derived field identifier drops it.
impl<'de> Deserialize<'de> for EntryKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<EntryKey, D::Error> {
        deserializer.deserialize_identifier(EntryKeyVisitor)
    }
}

/// Reads the name of one member of an `objectList` entry.
struct EntryKeyVisitor;

impl Visitor<'_> for EntryKeyVisitor {
    type Value = EntryKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the name of an objectList entry member")
    }

    // A refusal names a member by its Core name. The aliases of the entry's
    // context have been read already, and the keyword spelling `@type` is left
    // as written for the entry to read, so it is named `type` here.
    fn visit_str<E: DeserializeError>(self, name: &str) -> Result<EntryKey, E> {
        Ok(match name {
            compact_properties::OBJECT => EntryKey::Object,
            keyword::ID | keyword::ID_ALIAS => EntryKey::NodeReference,
            other => EntryKey::Unknown(WrittenWord::from(
                CoreTermAliases::keyword_spellings().core_name(Cow::Borrowed(other)).into_owned(),
            )),
        })
    }
}

/// Why an `objectList` entry written as an object names no target.
#[derive(Debug, Error)]
pub(crate) enum ObjectListEntryRefusal {
    /// The object holds no member.
    #[error("an objectList entry written as an object holds the single member 'object', and this one holds none")]
    Empty,
    /// The object names its target as a node reference, under `id`, `@id` or
    /// an alias of `@id`.
    #[error("an objectList entry written as an object holds the single member 'object', and this one is a node reference under 'id'")]
    NodeReference,
    /// The object's first member is none an entry holds.
    #[error("an objectList entry written as an object holds the single member 'object', and this one holds {member}")]
    Unknown {
        /// The member, by its Core name.
        member: WrittenWord,
    },
    /// The object holds a second member beside `object`.
    #[error("an objectList entry written as an object holds the single member 'object', and this one holds {beside} beside 'object'")]
    Crowded {
        /// The member written beside `object`.
        beside: EntryKey,
    },
}

impl<'a> IntoIterator for &'a RelationshipObjectList {
    type IntoIter = Iter<'a, Uri>;
    type Item = &'a Uri;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for RelationshipObjectList {
    type IntoIter = IntoIter<Uri>;
    type Item = Uri;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use crate::attribute::object_list::{EntryKey, NormalizedObjectList, ObjectListEntryRefusal, RelationshipObjectList};
    use andromeda_ngsi_ld_lexicon::uri::Uri;
    use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
    use andromeda_ngsi_ld_query::defined_token::WrittenWord;
    use sonic_rs::json;
    use std::str::FromStr;

    /// The refusal of `written` read as an `objectList`.
    fn refusal(written: &str) -> String {
        sonic_rs::from_str::<RelationshipObjectList>(written).expect_err(written).to_string()
    }

    /// The refusal of `written` read as an `objectList`, without the place the
    /// reader stopped at: an entry refusal travels as the reader's own error.
    fn entry_refusal(written: &str) -> String {
        JsonErrorText::without_position(&sonic_rs::from_str::<RelationshipObjectList>(written).expect_err(written)).to_string()
    }

    /// The word `word`, as a client wrote it.
    fn word(word: &str) -> WrittenWord {
        WrittenWord::from(word.to_owned())
    }

    /// The normalized representation of `targets`, as JSON.
    fn normalized(targets: &[&str]) -> sonic_rs::Value {
        sonic_rs::to_string(&NormalizedObjectList::new(targets))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("serialises")
    }

    /// Clause 4.5.22.2: "An array consisting of a single NGSI-LD Null … can be
    /// used as the right-hand side of the `objectList` … as well as in
    /// notifications and in temporal evolutions (for encoding a deleted
    /// `ListRelationship`)." An NGSI-LD Null is not a Relationship Object, so it
    /// is not wrapped as one. Because the typed member renders through the
    /// same function every payload rewrite uses, it cannot be wrapped on one
    /// path and left alone on the other.
    #[test]
    fn the_deletion_encoding_survives_both_readings_of_the_normalized_representation() {
        pretty_assertions::assert_eq!(normalized(&["urn:ngsi-ld:null"]), json!(["urn:ngsi-ld:null"]));
        pretty_assertions::assert_eq!(
            normalized(&["https://uri.etsi.org/ngsi-ld/null"]),
            json!([{"object": "https://uri.etsi.org/ngsi-ld/null"}]),
            "clause 3.1 names the URN alone, so the IRI is a target like any other"
        );

        let deleted = RelationshipObjectList(vec![Uri::from_str("urn:ngsi-ld:null").expect("the NGSI-LD Null is a URN")]);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&deleted)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            json!(["urn:ngsi-ld:null"])
        );
    }

    /// The deletion encoding is the array of exactly one NGSI-LD Null, so a list
    /// that merely contains one is still an ordered array of Relationship
    /// Objects.
    #[test]
    fn a_list_that_only_contains_the_null_sentinel_is_still_a_list_of_relationship_objects() {
        let mixed = RelationshipObjectList(vec![
            Uri::from_str("urn:ngsi-ld:null").expect("the NGSI-LD Null is a URN"),
            Uri::from_str("urn:ngsi-ld:Entity:1").expect("uri"),
        ]);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&mixed)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            json!([{"object": "urn:ngsi-ld:null"}, {"object": "urn:ngsi-ld:Entity:1"}])
        );
    }

    /// The targets of a list of any length other than one are each wrapped as a
    /// Relationship Object, the empty list included.
    #[test]
    fn the_normalized_representation_wraps_every_target() {
        pretty_assertions::assert_eq!(
            normalized(&["urn:ngsi-ld:A:1", "urn:ngsi-ld:A:2"]),
            json!([{"object": "urn:ngsi-ld:A:1"}, {"object": "urn:ngsi-ld:A:2"}])
        );
        pretty_assertions::assert_eq!(normalized(&["urn:ngsi-ld:A:1"]), json!([{"object": "urn:ngsi-ld:A:1"}]));
        pretty_assertions::assert_eq!(normalized(&[]), json!([]));
    }

    #[test]
    fn relationship_object_list_deserializes_string_entries() {
        let value: RelationshipObjectList = sonic_rs::from_value(&sonic_rs::json!(["urn:ngsi-ld:Entity:1"])).expect("objectList");
        pretty_assertions::assert_eq!(value.0.len(), 1);
    }

    /// Clauses 4.5.22.2 and 4.5.22.3 and Table 5.2.37-1 define an entry as a
    /// string or an object holding `object`; a node reference is neither, in
    /// either spelling clause 4.4 gives `id`, and its target is not read.
    #[test]
    fn an_entry_written_as_a_node_reference_is_refused_in_both_keyword_spellings() {
        for written in [
            r#"[{"id": "urn:ngsi-ld:Entity:1"}]"#,
            r#"[{"@id": "urn:ngsi-ld:Entity:1"}]"#,
            r#"[{"id": "not a uri"}]"#,
        ] {
            pretty_assertions::assert_eq!(entry_refusal(written), ObjectListEntryRefusal::NodeReference.to_string(), "{written}");
        }
    }

    #[test]
    fn an_entry_key_is_read_by_the_member_it_names() {
        for (name, key) in [
            ("object", EntryKey::Object),
            ("id", EntryKey::NodeReference),
            ("@id", EntryKey::NodeReference),
            ("o", EntryKey::Unknown(word("o"))),
            ("@type", EntryKey::Unknown(word("type"))),
        ] {
            pretty_assertions::assert_eq!(sonic_rs::from_value::<EntryKey>(&json!(name)).ok(), Some(key), "{name}");
        }
    }

    #[test]
    fn relationship_object_list_deserializes_object_entries() {
        let value: RelationshipObjectList = sonic_rs::from_value(&sonic_rs::json!([{ "object": "urn:ngsi-ld:Entity:1" }])).expect("objectList");
        pretty_assertions::assert_eq!(value.0.len(), 1);
    }

    /// Clause 4.5.22.2, Mandatory: an `objectList` is "an ordered array of
    /// Relationship Objects each consisting of a JSON object containing a
    /// single Attribute with a key called `object` and its value holding the
    /// Relationship's object represented by a URI", and Table 5.2.37-1 confines
    /// the bare-string spelling to the concise form. The model carries the
    /// normalized representation, so that is the array it writes.
    #[test]
    fn relationship_object_list_serialises_the_normalized_relationship_objects() {
        let list = RelationshipObjectList(vec![
            Uri::from_str("urn:ngsi-ld:Entity:1").expect("uri a"),
            Uri::from_str("urn:ngsi-ld:Entity:2").expect("uri b"),
        ]);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&list)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            sonic_rs::json!([{"object": "urn:ngsi-ld:Entity:1"}, {"object": "urn:ngsi-ld:Entity:2"}])
        );
    }

    /// Both spellings clause 4.5.22 gives the member name the same targets, so
    /// either one a Context Producer writes reads back as the normalized array.
    #[test]
    fn both_written_representations_serialise_back_to_the_normalized_one() {
        let concise: RelationshipObjectList =
            sonic_rs::from_value(&sonic_rs::json!(["urn:ngsi-ld:Entity:1", "urn:ngsi-ld:Entity:2"])).expect("concise objectList");
        let normalized: RelationshipObjectList =
            sonic_rs::from_value(&sonic_rs::json!([{"object": "urn:ngsi-ld:Entity:1"}, {"object": "urn:ngsi-ld:Entity:2"}])).expect("normalized objectList");
        pretty_assertions::assert_eq!(concise, normalized);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&concise)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            sonic_rs::json!([{"object": "urn:ngsi-ld:Entity:1"}, {"object": "urn:ngsi-ld:Entity:2"}])
        );
    }

    #[test]
    fn a_target_that_is_no_uri_is_refused_with_the_uri_reason_in_every_spelling() {
        for written in [r#"["not a uri"]"#, r#"[{"object": "not a uri"}]"#] {
            let refused = refusal(written);
            assert!(refused.starts_with("invalid URI: not a valid URN, URL or IRI"), "{written}: {refused}");
        }
    }

    /// A refusal names a member by its Core name, so the keyword spelling
    /// `@type` is named `type` (clause 4.4), as an alias of `@type` is.
    #[test]
    fn an_entry_object_with_an_unknown_member_is_refused_naming_it() {
        for (written, member) in [
            (r#"[{"subject": "urn:ngsi-ld:Entity:1"}]"#, "subject"),
            (r#"[{"@type": "urn:ngsi-ld:Entity:1"}]"#, "type"),
        ] {
            pretty_assertions::assert_eq!(
                entry_refusal(written),
                ObjectListEntryRefusal::Unknown { member: word(member) }.to_string(),
                "{written}"
            );
        }
    }

    /// Clause 4.5.22.2: a Relationship Object is "a JSON object containing a
    /// single Attribute with a key called `object`".
    #[test]
    fn an_entry_object_holding_no_member_or_a_second_one_is_refused() {
        pretty_assertions::assert_eq!(entry_refusal("[{}]"), ObjectListEntryRefusal::Empty.to_string());
        for (written, beside) in [
            (r#"[{"object": "urn:ngsi-ld:A:1", "id": "urn:ngsi-ld:A:2"}]"#, EntryKey::NodeReference),
            (r#"[{"object": "urn:ngsi-ld:A:1", "@id": "urn:ngsi-ld:A:2"}]"#, EntryKey::NodeReference),
            (r#"[{"object": "urn:ngsi-ld:A:1", "extra": 1}]"#, EntryKey::Unknown(word("extra"))),
        ] {
            pretty_assertions::assert_eq!(entry_refusal(written), ObjectListEntryRefusal::Crowded { beside }.to_string(), "{written}");
        }
    }

    #[test]
    fn an_entry_of_another_kind_is_refused_naming_the_spellings() {
        for written in ["[42]", "[null]", "[[\"urn:ngsi-ld:A:1\"]]"] {
            let refused = refusal(written);
            assert!(
                refused.contains("expected a relationship target URI or an {\"object\": ...} object"),
                "{written}: {refused}"
            );
        }
    }
}
