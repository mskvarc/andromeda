//! A member an update fragment may leave out, delete or set.
//!
//! Clauses 5.4 and 5.5.8 update a Subscription, a Context Source Registration
//! or a Snapshot with a fragment: a member the fragment does not mention keeps
//! its stored value, a member "whose value is an NGSI-LD Null" is deleted, and
//! any other value replaces it. Clause 4.5.0 rules a JSON `null` out ("null
//! cannot be used as a value") and spells the NGSI-LD Null as the URI
//! `urn:ngsi-ld:null`, or as an array holding it alone where an array is
//! required (read by [`clearable_array`](crate::clearable_array)).
//!
//! The URI is read as the Null on a member of any data type. A member typed as
//! a number, a boolean or an object can never hold that string, so the Null is
//! never mistaken for one of its values; on a text member clause 5.5.4 refuses
//! the URI as a first-level member value anywhere but in a fragment, so there
//! too it is never a value. Clause 5.2.1 refuses the Null outside an update,
//! which [`Clearable::into_created`] leaves to the caller to have checked.

use crate::ngsi_ld_null_spotting::{NullSighting, NullSpotting};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::{NULL_URI, is_ngsi_ld_null};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeSeed};
use std::{cell::Cell, marker::PhantomData};

/// A member of an update fragment, as the fragment wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clearable<T> {
    /// The fragment does not mention the member, which keeps its stored value.
    Absent,
    /// The fragment wrote the NGSI-LD Null (clause 4.5.0), which deletes the
    /// member from a stored one (clause 5.5.8).
    NgsiLdNull,
    /// The fragment wrote a value, which replaces the stored one.
    Set(T),
}

impl<T> Clearable<T> {
    /// The member a fragment does not mention.
    #[must_use]
    pub const fn absent() -> Clearable<T> {
        Clearable::Absent
    }

    /// Whether the fragment does not mention the member.
    #[must_use]
    pub const fn is_absent(&self) -> bool {
        matches!(self, Clearable::Absent)
    }

    /// The member of a body that names a value or leaves the member out, which
    /// is how a stored resource is written back as a request.
    #[must_use]
    pub fn from_option(value: Option<T>) -> Clearable<T> {
        value.map_or(Clearable::Absent, Clearable::Set)
    }

    /// The member of a fragment that leaves the target holding `value`
    /// whatever it held before: the value, or the NGSI-LD Null that deletes
    /// the target's member where `value` is none (clause 5.5.8).
    #[must_use]
    pub fn replacing(value: Option<T>) -> Clearable<T> {
        value.map_or(Clearable::NgsiLdNull, Clearable::Set)
    }

    /// The member a fragment wrote as the string `text`: the NGSI-LD Null, or
    /// the value `parse` reads from it.
    ///
    /// # Errors
    ///
    /// Returns `parse`'s refusal of a string that is not the Null.
    pub fn from_text<E>(text: &str, parse: impl FnOnce(&str) -> Result<T, E>) -> Result<Clearable<T>, E> {
        if is_ngsi_ld_null(text) {
            return Ok(Clearable::NgsiLdNull);
        }
        parse(text).map(Clearable::Set)
    }

    /// Whether the fragment wrote the NGSI-LD Null, which clause 5.2.1 refuses
    /// outside an update.
    #[must_use]
    pub const fn is_ngsi_ld_null(&self) -> bool {
        matches!(self, Clearable::NgsiLdNull)
    }

    /// The member with a deletion left out: the NGSI-LD Null becomes the
    /// absent member, anything else is kept.
    #[must_use]
    pub fn without_deletion(self) -> Clearable<T> {
        match self {
            Clearable::NgsiLdNull => Clearable::Absent,
            kept @ (Clearable::Absent | Clearable::Set(_)) => kept,
        }
    }

    /// The value the fragment wrote, if it wrote one.
    #[must_use]
    pub const fn as_set(&self) -> Option<&T> {
        match self {
            Clearable::Set(value) => Some(value),
            Clearable::Absent | Clearable::NgsiLdNull => None,
        }
    }

    /// The value the fragment wrote, if it wrote one, for the caller to change.
    pub const fn as_set_mut(&mut self) -> Option<&mut T> {
        match self {
            Clearable::Set(value) => Some(value),
            Clearable::Absent | Clearable::NgsiLdNull => None,
        }
    }

    /// The member in the same state, its value converted by `convert`.
    #[must_use]
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> Clearable<U> {
        match self {
            Clearable::Absent => Clearable::Absent,
            Clearable::NgsiLdNull => Clearable::NgsiLdNull,
            Clearable::Set(value) => Clearable::Set(convert(value)),
        }
    }

    /// The member a create body holds: a create has nothing stored, so a
    /// member it leaves out is absent. A create that wrote the NGSI-LD Null is
    /// refused before this is read (clause 5.2.1).
    #[must_use]
    pub fn into_created(self) -> Option<T> {
        match self {
            Clearable::Set(value) => Some(value),
            Clearable::Absent | Clearable::NgsiLdNull => None,
        }
    }

    /// Whether applying the fragment over the `stored` member changes its
    /// value: a value that differs from the stored one, or the NGSI-LD Null
    /// over a stored member.
    #[must_use]
    pub fn changes(&self, stored: Option<&T>) -> bool
    where
        T: PartialEq,
    {
        match self {
            Clearable::Absent => false,
            Clearable::NgsiLdNull => stored.is_some(),
            Clearable::Set(value) => stored != Some(value),
        }
    }

    /// The member after the fragment is applied over the `stored` one.
    #[must_use]
    pub fn applied_over(self, stored: Option<T>) -> Option<T> {
        match self {
            Clearable::Absent => stored,
            Clearable::NgsiLdNull => None,
            Clearable::Set(value) => Some(value),
        }
    }

    /// Write the member as the fragment wrote it, its value by `set`: the
    /// NGSI-LD Null as the URI, and an absent member, which a carrier field
    /// skips, as nothing.
    ///
    /// # Errors
    ///
    /// Returns the serializer's own error when the member cannot be written.
    pub fn serialize_with<S: Serializer>(&self, serializer: S, set: impl FnOnce(&T, S) -> Result<S::Ok, S::Error>) -> Result<S::Ok, S::Error> {
        match self {
            Clearable::Set(value) => set(value, serializer),
            Clearable::NgsiLdNull => serializer.serialize_str(NULL_URI.as_str()),
            Clearable::Absent => serializer.serialize_none(),
        }
    }
}

impl<T: Clone> Clearable<T> {
    /// The member after a borrowed fragment is applied over the `stored` one,
    /// as [`Clearable::applied_over`] gives it.
    #[must_use]
    pub fn resolved_over(&self, stored: Option<T>) -> Option<T> {
        match self {
            Clearable::Absent => stored,
            Clearable::NgsiLdNull => None,
            Clearable::Set(value) => Some(value.clone()),
        }
    }
}

// A derive would bound `T: Default`, which a member such as a `GeoQuery` is not,
// while the absent member needs no value.
impl<T> Default for Clearable<T> {
    fn default() -> Clearable<T> {
        Clearable::absent()
    }
}

// A derive cannot read the NGSI-LD Null of a member whose own type is no
// string: the string is told from the value before the value is read.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Clearable<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Clearable<T>, D::Error> {
        ClearableSeed::new(PhantomData).deserialize(deserializer)
    }
}

// A derive cannot write the NGSI-LD Null as the URI and leave `Absent`
// unwritten; a carrier field skips an absent member with `skip_serializing_if`.
impl<T: Serialize> Serialize for Clearable<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize_with(serializer, T::serialize)
    }
}

/// Reads a member as [`Clearable`] does, its value read by a seed: the
/// NGSI-LD Null is told from a value, which every other JSON value is handed
/// on to the seed to be read as.
#[derive(Debug, Clone, Copy)]
pub struct ClearableSeed<S>(S);

impl<S> ClearableSeed<S> {
    /// Read a member whose value `seed` reads.
    #[must_use]
    pub const fn new(seed: S) -> ClearableSeed<S> {
        ClearableSeed(seed)
    }
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for ClearableSeed<S> {
    type Value = Clearable<S::Value>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Clearable<S::Value>, D::Error> {
        let sighting = Cell::new(NullSighting::Unseen);
        match self.0.deserialize(NullSpotting::new(deserializer, &sighting)) {
            Ok(value) => Ok(Clearable::Set(value)),
            Err(refusal) => match sighting.get() {
                NullSighting::Seen => Ok(Clearable::NgsiLdNull),
                NullSighting::Unseen => Err(refusal),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        clearable::Clearable,
        request_body::{Bounding, HeldMembers, RequestBody},
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_representation::{
        container_terms::ContainerTerms,
        context_terms::ContextTerms,
        core_term_aliases::CoreTermAliases,
        expansion_key_terms::ExpansionKeyTerms,
    };
    use serde::{Deserialize, Serialize, de::IgnoredAny};
    use sonic_rs::json;
    use std::collections::BTreeMap;

    /// A merge fragment whose members hold JSON as written.
    #[derive(Debug, Deserialize)]
    struct WrittenFragment {
        #[serde(default)]
        value: Clearable<JsonLiteral>,
        #[serde(default)]
        number: Clearable<JsonNumber>,
        #[serde(default)]
        ignored: Clearable<IgnoredAny>,
        #[serde(default)]
        kind: Clearable<Kind>,
    }

    impl RequestBody for WrittenFragment {
        const BOUNDING: Bounding<WrittenFragment> = Bounding::NothingToBound;
        const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
    }

    /// A fragment whose member is an object naming a core term.
    #[derive(Debug, Deserialize)]
    struct TypedFragment {
        #[serde(default)]
        member: Clearable<Typed>,
    }

    impl RequestBody for TypedFragment {
        const BOUNDING: Bounding<TypedFragment> = Bounding::NothingToBound;
        const HELD_MEMBERS: HeldMembers = HeldMembers::ReadByProcessor;
    }

    /// An object naming the core term `type`.
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    struct Typed {
        #[serde(rename = "type")]
        kind: String,
    }

    /// The terms of a context aliasing `kind` to `type`.
    fn aliasing() -> ContextTerms {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("kind", "type");
        ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
    }

    /// A member read as an enum, a unit variant spelled as a string.
    #[derive(Debug, PartialEq, Eq, Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum Kind {
        Plain,
    }

    /// A carrier standing in for an update fragment.
    #[derive(Debug, Serialize, Deserialize)]
    struct Fragment {
        #[serde(default, skip_serializing_if = "Clearable::is_absent")]
        number: Clearable<f64>,
        #[serde(default, skip_serializing_if = "Clearable::is_absent")]
        flag: Clearable<bool>,
        #[serde(default, skip_serializing_if = "Clearable::is_absent")]
        text: Clearable<String>,
        #[serde(default, skip_serializing_if = "Clearable::is_absent")]
        object: Clearable<BTreeMap<String, u8>>,
    }

    fn read(fragment: &sonic_rs::Value) -> Result<Fragment, sonic_rs::Error> {
        sonic_rs::from_str(&fragment.to_string())
    }

    /// Clause 5.5.8: a member is told absent from deleted from set, and each
    /// is written back as it was read.
    #[test]
    fn a_member_is_told_absent_from_deleted_from_set() {
        let absent = read(&json!({})).expect("absent");
        assert!(absent.number.is_absent() && absent.flag.is_absent() && absent.text.is_absent() && absent.object.is_absent());
        let set = read(&json!({"number": 5, "flag": false, "text": "a", "object": {"k": 1}})).expect("values");
        pretty_assertions::assert_eq!(set.number, Clearable::Set(5.0));
        pretty_assertions::assert_eq!(set.flag, Clearable::Set(false));
        pretty_assertions::assert_eq!(set.text, Clearable::Set("a".to_owned()));
        pretty_assertions::assert_eq!(set.object, Clearable::Set(BTreeMap::from([("k".to_owned(), 1)])));
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&absent)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("writes"),
            json!({})
        );
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&set)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("writes"),
            json!({"number": 5.0, "flag": false, "text": "a", "object": {"k": 1}})
        );
    }

    /// Clause 4.5.0 with clause 5.5.8: the NGSI-LD Null deletes a member of any
    /// data type, a number, a boolean, a text and an object alike, and is
    /// written back as the URI.
    #[test]
    fn the_ngsi_ld_null_deletes_a_member_of_any_data_type() {
        let null = json!({"number": "urn:ngsi-ld:null", "flag": "urn:ngsi-ld:null", "text": "urn:ngsi-ld:null", "object": "urn:ngsi-ld:null"});
        let deleted = read(&null).expect("the Null");
        assert!(deleted.number.is_ngsi_ld_null() && deleted.flag.is_ngsi_ld_null() && deleted.text.is_ngsi_ld_null() && deleted.object.is_ngsi_ld_null());
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&deleted)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("writes"),
            null
        );
    }

    /// Clauses 4.6.3 and 4.6.4 keep a number's value: a member read as written
    /// keeps every digit of a number the fragment holds at its top level.
    #[test]
    fn a_number_member_is_read_as_written() {
        for written in ["1.50", "123456789012345678901234567890", "1e400"] {
            let fragment: WrittenFragment = sonic_rs::from_str(&format!(r#"{{"value": {written}, "number": {written}}}"#)).expect(written);
            pretty_assertions::assert_eq!(fragment.value, Clearable::Set(JsonLiteral::admit(written).expect(written)), "{written}");
            pretty_assertions::assert_eq!(fragment.number, Clearable::Set(written.parse::<JsonNumber>().expect(written)), "{written}");
        }
    }

    /// Clause 4.5.0 with clause 5.5.8: the NGSI-LD Null is told apart on a
    /// member read as written, as an enum and as ignored alike, and a JSON
    /// `null` is refused on each.
    #[test]
    fn the_ngsi_ld_null_is_told_apart_on_a_member_read_as_written() {
        let null = r#"{"value": "urn:ngsi-ld:null", "number": "urn:ngsi-ld:null", "ignored": "urn:ngsi-ld:null", "kind": "urn:ngsi-ld:null"}"#;
        let deleted: WrittenFragment = sonic_rs::from_str(null).expect("the Null");
        assert!(deleted.value.is_ngsi_ld_null() && deleted.number.is_ngsi_ld_null() && deleted.ignored.is_ngsi_ld_null() && deleted.kind.is_ngsi_ld_null());
        let set: WrittenFragment = sonic_rs::from_str(r#"{"value": "urn:ngsi-ld:other", "ignored": {"a": [1]}, "kind": "plain"}"#).expect("values");
        pretty_assertions::assert_eq!(set.value, Clearable::Set(JsonLiteral::admit(r#""urn:ngsi-ld:other""#).expect("a string")));
        assert!(matches!(set.ignored, Clearable::Set(IgnoredAny)));
        pretty_assertions::assert_eq!(set.kind, Clearable::Set(Kind::Plain));
        for member in ["value", "number", "ignored", "kind"] {
            assert!(sonic_rs::from_str::<WrittenFragment>(&format!(r#"{{"{member}": null}}"#)).is_err(), "{member}");
        }
    }

    /// Clause 5.5.7 with clause 5.5.8: read through the terms of its context,
    /// a member keeps the aliases inside its value, the Null is told apart and
    /// a number keeps every digit.
    #[test]
    fn a_member_read_through_its_context_keeps_aliases_numbers_and_the_null() {
        let terms = aliasing();
        let typed = TypedFragment::from_request_text(br#"{"member": {"kind": "Point"}}"#, terms.reading()).expect("an aliased member");
        pretty_assertions::assert_eq!(typed.member, Clearable::Set(Typed { kind: "Point".to_owned() }));
        let deleted = TypedFragment::from_request_text(br#"{"member": "urn:ngsi-ld:null"}"#, terms.reading()).expect("the Null");
        assert!(deleted.member.is_ngsi_ld_null());
        let written = WrittenFragment::from_request_text(br#"{"value": 1e400, "number": 123456789012345678901234567890}"#, terms.reading()).expect("numbers");
        pretty_assertions::assert_eq!(written.value, Clearable::Set(JsonLiteral::admit("1e400").expect("a number")));
        pretty_assertions::assert_eq!(
            written.number,
            Clearable::Set("123456789012345678901234567890".parse::<JsonNumber>().expect("a number"))
        );
    }

    /// Clause 4.5.0: "null cannot be used as a value in NGSI-LD".
    #[test]
    fn a_json_null_is_refused_on_every_member() {
        for member in ["number", "flag", "text", "object"] {
            let refusal = read(&json!({ member: null })).expect_err("a JSON null is no value");
            assert!(refusal.to_string().starts_with("invalid type: null"), "{member}: {refusal}");
        }
    }

    #[test]
    fn a_member_of_the_wrong_type_is_refused() {
        for fragment in [
            json!({"number": "five"}),
            json!({"flag": "false"}),
            json!({"flag": 1}),
            json!({"text": 5}),
            json!({"object": [1]}),
        ] {
            assert!(read(&fragment).is_err(), "{fragment}");
        }
    }

    /// A number that is no integer is read whole, and an object member keeps
    /// every member, the first one included.
    #[test]
    fn a_fraction_and_every_member_of_an_object_are_read() {
        let values = read(&json!({"number": 2.5, "object": {"a": 1, "b": 2}})).expect("values");
        pretty_assertions::assert_eq!(values.number, Clearable::Set(2.5));
        pretty_assertions::assert_eq!(values.object, Clearable::Set(BTreeMap::from([("a".to_owned(), 1), ("b".to_owned(), 2)])));
        let empty = read(&json!({"object": {}})).expect("an empty object");
        pretty_assertions::assert_eq!(empty.object, Clearable::Set(BTreeMap::new()));
    }

    /// Only the one spelling clause 3.1 defines is the Null.
    #[test]
    fn a_string_that_only_resembles_the_null_is_a_value() {
        let text = read(&json!({"text": "ngsi-ld:null"})).expect("a value");
        pretty_assertions::assert_eq!(text.text, Clearable::Set("ngsi-ld:null".to_owned()));
    }

    /// Clause 5.8.3: applied over a stored member, an absent one keeps it, a
    /// deleted one removes it and a set one replaces it.
    #[test]
    fn a_fragment_member_is_applied_over_the_stored_one() {
        pretty_assertions::assert_eq!(Clearable::Absent.applied_over(Some(1)), Some(1));
        pretty_assertions::assert_eq!(Clearable::<u8>::NgsiLdNull.applied_over(Some(1)), None);
        pretty_assertions::assert_eq!(Clearable::Set(2).applied_over(Some(1)), Some(2));
        pretty_assertions::assert_eq!(Clearable::Set(2).applied_over(None), Some(2));
    }

    /// Clause 5.5.8: a replacing member leaves the stored one holding the
    /// value, or nothing where there is no value, whatever it held.
    #[test]
    fn a_replacing_member_leaves_the_stored_one_holding_exactly_the_value() {
        for stored in [None, Some(1)] {
            pretty_assertions::assert_eq!(Clearable::replacing(Some(2)).applied_over(stored), Some(2));
            pretty_assertions::assert_eq!(Clearable::<u8>::replacing(None).applied_over(stored), None);
        }
        pretty_assertions::assert_eq!(Clearable::<u8>::replacing(None), Clearable::NgsiLdNull);
    }

    /// A create has nothing stored, so only a set member survives.
    #[test]
    fn a_created_member_is_present_only_when_set() {
        pretty_assertions::assert_eq!(Clearable::<u8>::Absent.into_created(), None);
        pretty_assertions::assert_eq!(Clearable::<u8>::NgsiLdNull.into_created(), None);
        pretty_assertions::assert_eq!(Clearable::Set(3).into_created(), Some(3));
    }

    #[test]
    fn mapping_a_member_keeps_its_state_and_converts_its_value() {
        pretty_assertions::assert_eq!(Clearable::<u8>::Absent.map(u16::from), Clearable::Absent);
        pretty_assertions::assert_eq!(Clearable::<u8>::NgsiLdNull.map(u16::from), Clearable::NgsiLdNull);
        pretty_assertions::assert_eq!(Clearable::Set(3_u8).map(u16::from), Clearable::Set(3_u16));
    }

    #[test]
    fn a_borrowed_fragment_member_resolves_over_the_stored_one() {
        pretty_assertions::assert_eq!(Clearable::<u8>::Absent.resolved_over(Some(1)), Some(1));
        pretty_assertions::assert_eq!(Clearable::<u8>::NgsiLdNull.resolved_over(Some(1)), None);
        pretty_assertions::assert_eq!(Clearable::Set(2).resolved_over(Some(1)), Some(2));
    }

    #[test]
    fn a_text_member_is_parsed_unless_it_is_the_null() {
        pretty_assertions::assert_eq!(Clearable::from_text("7", str::parse::<u8>), Ok(Clearable::Set(7)));
        pretty_assertions::assert_eq!(Clearable::from_text("urn:ngsi-ld:null", str::parse::<u8>), Ok(Clearable::NgsiLdNull));
        assert!(Clearable::from_text("seven", str::parse::<u8>).is_err());
    }

    #[test]
    fn a_fragment_changes_a_member_only_when_the_value_it_leaves_differs() {
        assert!(!Clearable::<u8>::Absent.changes(Some(&1)));
        assert!(!Clearable::<u8>::Absent.changes(None));
        assert!(!Clearable::Set(1_u8).changes(Some(&1)));
        assert!(Clearable::Set(2_u8).changes(Some(&1)));
        assert!(Clearable::Set(1_u8).changes(None));
        assert!(Clearable::<u8>::NgsiLdNull.changes(Some(&1)));
        assert!(!Clearable::<u8>::NgsiLdNull.changes(None));
    }
}
