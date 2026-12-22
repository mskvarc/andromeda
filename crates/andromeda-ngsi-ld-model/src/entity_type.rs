//! The `type` member of an entity, which carries one type name or several (ETSI GS CIM 009 clause 5.2.4).

use crate::attribute::one_or_many::OneOrMany;
use andromeda_ngsi_ld_entity::entity_types::distinct_types;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use serde::{Deserialize, Serialize};
use std::{
    mem,
    slice::{Iter, from_ref},
};

/// Single or multiple entity type values (clause 5.2.4).
///
/// Read as a `String` or `String[]` member, so a name outside the clause 4.6.2
/// grammar is refused with the grammar's own reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, from = "OneOrMany<EntityTypeName>")]
pub enum EntityTypeValue {
    /// Exactly one type.
    Single(EntityTypeName),
    /// Several types declared together.
    Multiple(Vec<EntityTypeName>),
}

impl EntityTypeValue {
    /// The value naming `names` in order, each once: clause 4.5.1 writes the
    /// type of an Entity that has one as its name, and an array only for "an
    /// Entity that has multiple Entity Types".
    #[must_use]
    pub fn naming(names: impl IntoIterator<Item = EntityTypeName>) -> EntityTypeValue {
        match <[EntityTypeName; 1]>::try_from(distinct_types(names)) {
            Ok([name]) => EntityTypeValue::Single(name),
            Err(names) => EntityTypeValue::Multiple(names),
        }
    }

    /// Add the names of `received` this value lacks, after its own.
    pub fn add(&mut self, received: EntityTypeValue) {
        let held = mem::replace(self, EntityTypeValue::Multiple(Vec::new()));
        *self = EntityTypeValue::naming(held.into_names().into_iter().chain(received.into_names()));
    }

    /// Give the contained type names up, in order.
    #[must_use]
    pub fn into_names(self) -> Vec<EntityTypeName> {
        match self {
            EntityTypeValue::Single(name) => vec![name],
            EntityTypeValue::Multiple(names) => names,
        }
    }

    /// Iterate the contained type names uniformly regardless of variant.
    pub fn iter(&self) -> Iter<'_, EntityTypeName> {
        match self {
            EntityTypeValue::Single(name) => from_ref(name).iter(),
            EntityTypeValue::Multiple(names) => names.iter(),
        }
    }
}

// Hand-written: the two enums carry the same payloads under different variant
// names, and no derive maps one enum onto another.
impl From<OneOrMany<EntityTypeName>> for EntityTypeValue {
    fn from(written: OneOrMany<EntityTypeName>) -> EntityTypeValue {
        match written {
            OneOrMany::One(name) => EntityTypeValue::Single(name),
            OneOrMany::Many(names) => EntityTypeValue::Multiple(names),
        }
    }
}

// Borrowed iteration goes through the inherent `iter`; the impl is what lets a
// `&EntityTypeValue` be used directly in a `for` loop or an iterator adapter.
impl<'a> IntoIterator for &'a EntityTypeValue {
    type Item = &'a EntityTypeName;
    type IntoIter = Iter<'a, EntityTypeName>;

    fn into_iter(self) -> Iter<'a, EntityTypeName> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use crate::entity_type::EntityTypeValue;

    #[test]
    fn an_entity_type_value_keeps_the_single_and_array_wire_forms_apart() {
        let single: EntityTypeValue = sonic_rs::from_value(&sonic_rs::json!("Building")).expect("single");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&single)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            sonic_rs::json!("Building")
        );
        pretty_assertions::assert_eq!(single.iter().count(), 1);

        let multiple: EntityTypeValue = sonic_rs::from_value(&sonic_rs::json!(["Building", "Venue"])).expect("multiple");
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&multiple)
                .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
                .expect("serialises"),
            sonic_rs::json!(["Building", "Venue"])
        );
        pretty_assertions::assert_eq!(multiple.iter().count(), 2);
    }

    /// Clause 4.5.1: one type is written as its name, several as an array.
    #[test]
    fn one_distinct_name_is_written_alone_and_several_as_an_array() {
        let name = |raw: &str| raw.parse().expect("a type name");
        for (names, written) in [
            (vec!["Pond"], EntityTypeValue::Single(name("Pond"))),
            (vec!["Pond", "Pond"], EntityTypeValue::Single(name("Pond"))),
            (vec!["Pond", "Basin", "Pond"], EntityTypeValue::Multiple(vec![name("Pond"), name("Basin")])),
        ] {
            pretty_assertions::assert_eq!(EntityTypeValue::naming(names.iter().copied().map(name)), written, "{names:?}");
        }
    }

    #[test]
    fn a_malformed_type_name_and_a_type_of_another_kind_are_refused_for_different_reasons() {
        let malformed = sonic_rs::from_str::<EntityTypeValue>(r#""Bio-geographicalRegion""#).expect_err("a hyphenated name");
        assert!(
            malformed.to_string().contains("a name must be a term, a compact IRI or an absolute IRI"),
            "{malformed}"
        );
        let in_array = sonic_rs::from_str::<EntityTypeValue>(r#"["Building", "Bio-geographicalRegion"]"#).expect_err("a hyphenated name");
        assert!(
            in_array.to_string().contains("a name must be a term, a compact IRI or an absolute IRI"),
            "{in_array}"
        );
        let number = sonic_rs::from_str::<EntityTypeValue>("42").expect_err("a number");
        assert!(number.to_string().contains("expected a string or an array of strings"), "{number}");
    }
}
