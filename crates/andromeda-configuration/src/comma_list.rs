//! A flat list setting that an environment variable can set.
//!
//! An environment variable sets scalars only, so a list setting set from one
//! is written as its members separated by commas
//! (`ANDROMEDA__HTTP__COMPRESSION__ALGORITHMS=gzip,zstd`). A configuration
//! file writes the same setting as an array. Only fields whose type is a list
//! read a comma-separated string, so a comma inside a scalar, such as one in a
//! database URL, is never split.

use serde::{
    Deserialize,
    Deserializer,
    de::{Error, SeqAccess, Visitor, value::StrDeserializer},
};
use std::{fmt, iter, marker::PhantomData};

/// Read a list setting written as an array or as comma-separated members.
///
/// Each member of a comma-separated string is trimmed and read as one member;
/// an empty string is the empty list.
///
/// # Errors
///
/// Returns the deserializer's error for a value that is neither, or the error
/// of the first member that does not read as one, which names that member.
pub fn array_or_comma_list<'de, D, C>(deserializer: D) -> Result<C, D::Error>
where
    D: Deserializer<'de>,
    C: IntoIterator + FromIterator<<C as IntoIterator>::Item>,
    C::Item: Deserialize<'de>,
{
    deserializer.deserialize_any(ListVisitor(PhantomData))
}

/// The members of `text`, separated by commas, each trimmed and read as one
/// member; an empty string is the empty list.
///
/// # Errors
///
/// Returns the error of the first member that does not read as one.
pub(crate) fn comma_separated<'de, C, T, E>(text: &str) -> Result<C, E>
where
    C: FromIterator<T>,
    T: Deserialize<'de>,
    E: Error,
{
    text.split(',')
        .map(str::trim)
        .filter(|member| !member.is_empty())
        .map(|member| T::deserialize(StrDeserializer::<E>::new(member)))
        .collect()
}

/// Reads a list setting from either of its spellings, so the error of a
/// member that does not read is the member's own in both.
struct ListVisitor<C>(PhantomData<C>);

impl<'de, C> Visitor<'de> for ListVisitor<C>
where
    C: IntoIterator + FromIterator<<C as IntoIterator>::Item>,
    C::Item: Deserialize<'de>,
{
    type Value = C;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an array, or its members separated by commas")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut members: A) -> Result<C, A::Error> {
        iter::from_fn(|| members.next_element().transpose()).collect()
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<C, E> {
        comma_separated(text)
    }
}

#[cfg(test)]
mod tests {
    use crate::{address_rule::AddressRule, comma_list::array_or_comma_list, schema::content_coding::ContentCoding};
    use enumset::EnumSet;
    use pretty_assertions::assert_eq;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Codings {
        #[serde(deserialize_with = "array_or_comma_list")]
        algorithms: EnumSet<ContentCoding>,
    }

    #[derive(Debug, Deserialize)]
    struct Rules {
        #[serde(deserialize_with = "array_or_comma_list")]
        rules: Vec<AddressRule>,
    }

    #[test]
    fn an_array_and_a_comma_list_read_the_same_members() {
        let array: Codings = toml::from_str("algorithms = [\"gzip\", \"zstd\"]").expect("an array");
        let commas: Codings = toml::from_str("algorithms = \"gzip, zstd\"").expect("a comma list");
        assert_eq!(array.algorithms, ContentCoding::Gzip | ContentCoding::Zstd);
        assert_eq!(commas.algorithms, array.algorithms);
    }

    #[test]
    fn an_empty_string_is_the_empty_list_and_an_unknown_member_is_refused() {
        let empty: Codings = toml::from_str("algorithms = \"\"").expect("an empty list");
        assert!(empty.algorithms.is_empty());
        assert!(toml::from_str::<Codings>("algorithms = \"gzip,lzma\"").is_err());
    }

    #[test]
    fn an_array_and_a_comma_list_of_address_rules_read_the_same_rules() {
        let array: Rules = toml::from_str("rules = [\"10.2.0.0/24\", \"10.3.0.17\"]").expect("an array");
        let commas: Rules = toml::from_str("rules = \"10.2.0.0/24,10.3.0.17\"").expect("a comma list");
        assert_eq!(array.rules.len(), 2);
        assert_eq!(commas.rules, array.rules);
    }

    #[test]
    fn a_member_that_does_not_read_is_named_in_the_error_of_either_spelling() {
        for written in ["rules = [\"10.2.0.0/24\", \"example.org\"]", "rules = \"10.2.0.0/24,example.org\""] {
            let message = toml::from_str::<Rules>(written).expect_err("example.org is no address").to_string();
            assert!(message.contains("example.org"), "{written}: {message}");
        }
    }

    #[test]
    fn a_value_that_is_neither_spelling_is_refused() {
        assert!(toml::from_str::<Rules>("rules = 7").is_err());
    }
}
