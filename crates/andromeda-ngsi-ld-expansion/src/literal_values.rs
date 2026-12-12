//! Counting the values of a JSON literal a Property carries, under no
//! context or under the `@list` containers of the request's context.
//!
//! A scalar is one value, an array is the values of its elements, and a
//! non-empty object is one value plus the values of its members. A member
//! written under a term, or under a keyword whose value expansion expands as it
//! expands a term's (`@list`, `@set`, `@nest`, `@graph`, `@included`,
//! `@reverse`), is descended into. Any other keyword member (`@value`, `@id`,
//! `@type`, ...) holds what expansion keeps as written or reads as one
//! identifier, which the document census counts with the value object or node
//! holding it. The count is taken from the text token by token, so nothing is
//! built and a literal far over the limit is refused at the first value past
//! it.
//!
//! Read under no context, the count is what the census counts for a literal
//! whose terms all map to IRIs and declare neither a type nor a container. A
//! context moves the census either way: a `@list` container adds the list
//! object it wraps a member's values in, while a member the context drops
//! counts nothing there, the value of a term typed `@json` counts once, and
//! the object of a container map, a set or a nest is no value of its own.
//! Read with the terms of the request's context that have a `@list`
//! container, each list the value expands to is counted too.

use andromeda_ngsi_ld_number::json_value::{
    json_tokens::{JsonToken, JsonTokens},
    value_census::{ValueCensusError, ValueLimitExceeded, ValueTally},
};
use jsonld::syntax::Keyword;
use std::mem;

/// The innermost container open around the count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenContainer {
    /// An array, whose elements are counted; a list (`list`) makes every
    /// array it holds a list of its own.
    Array {
        /// Whether the array is the items of a list object.
        list: bool,
    },
    /// An object, counted once with its first member; `counted` once it is.
    Object {
        /// Whether the object was counted.
        counted: bool,
    },
}

/// What expansion makes of the value written next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Listing {
    /// The value of a term with a `@list` container: one list object holding
    /// the value, or the items of an array.
    ListTerm,
    /// The value of `@list`: the items of the list object holding it, which
    /// that object counts.
    ListKeyword,
    /// Any other value.
    Plain,
}

/// Count the values of the JSON `text` into `tally`, under no context.
///
/// # Errors
///
/// Returns [`ValueCensusError::OverLimit`] once the tally passes its limit,
/// and [`ValueCensusError::Syntax`] for a text that is no JSON.
pub(crate) fn count_literal(tally: &ValueTally, text: &str) -> Result<(), ValueCensusError> {
    count_literal_under(tally, text, ListedValue::Plain, |_term| false)
}

/// Whether a value is written under a term with a `@list` container.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ListedValue {
    /// Under such a term: the value is a list object.
    UnderListTerm,
    /// Under any other.
    Plain,
}

/// Count the values of the JSON `text`, written as `listed` says, into
/// `tally`, every member written under a term `list_term` names a term with a
/// `@list` container (JSON-LD 1.1 expansion algorithm step 13.7.2 and Value
/// Expansion of an array): its value is one list object, counted once, empty
/// or not, and every array inside a list is a list of its own.
///
/// # Errors
///
/// As [`count_literal`].
pub(crate) fn count_literal_under(tally: &ValueTally, text: &str, listed: ListedValue, list_term: impl Fn(&str) -> bool) -> Result<(), ValueCensusError> {
    let refused = |ValueLimitExceeded { limit }| ValueCensusError::OverLimit { limit };
    let mut tokens = JsonTokens::of_text(text);
    let mut open = Vec::new();
    // The containers open inside the value of an uncounted member, and whether
    // the next value is such a value.
    let mut passed_over = 0_usize;
    let mut uncounted_value = false;
    let mut listing = match listed {
        ListedValue::UnderListTerm => Listing::ListTerm,
        ListedValue::Plain => Listing::Plain,
    };
    while let Some(token) = tokens.next_token()? {
        if passed_over > 0 || uncounted_value {
            match token {
                JsonToken::ArrayStart | JsonToken::ObjectStart => passed_over += 1,
                JsonToken::ArrayEnd | JsonToken::ObjectEnd => passed_over -= 1,
                JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) | JsonToken::MemberName(_) => {}
            }
            uncounted_value = false;
            continue;
        }
        let in_list = matches!(open.last(), Some(OpenContainer::Array { list: true }));
        let value = mem::replace(&mut listing, Listing::Plain);
        match token {
            JsonToken::ArrayStart => {
                if in_list || value == Listing::ListTerm {
                    tally.admit_one().map_err(refused)?;
                }
                open.push(OpenContainer::Array {
                    list: in_list || value != Listing::Plain,
                });
            }
            JsonToken::ObjectStart => {
                if value == Listing::ListTerm {
                    tally.admit_one().map_err(refused)?;
                }
                open.push(OpenContainer::Object { counted: false });
            }
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => {
                open.pop();
            }
            JsonToken::MemberName(name) => {
                if let Some(object @ OpenContainer::Object { counted: false }) = open.last_mut() {
                    *object = OpenContainer::Object { counted: true };
                    tally.admit_one().map_err(refused)?;
                }
                uncounted_value = MemberKind::of(name.as_str()) == MemberKind::Uncounted;
                listing = if matches!(Keyword::try_from(name.as_str()), Ok(Keyword::List)) {
                    Listing::ListKeyword
                } else if list_term(name.as_str()) {
                    Listing::ListTerm
                } else {
                    Listing::Plain
                };
            }
            JsonToken::Null => {}
            JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) => {
                if value == Listing::ListTerm {
                    tally.admit_one().map_err(refused)?;
                }
                tally.admit_one().map_err(refused)?;
            }
        }
    }
    Ok(())
}

/// What the name of an object member says about the member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MemberKind {
    /// A keyword whose value expansion keeps as written or reads as one
    /// identifier, or a name of the keyword form expansion ignores: a member
    /// whose values the census does not count by value.
    Uncounted,
    /// A term, or a keyword whose value expansion expands: a member whose
    /// values the census counts.
    Counted,
}

impl MemberKind {
    /// The kind of the member written under `name`.
    fn of(name: &str) -> MemberKind {
        if expands_values(name) || !name.starts_with('@') {
            MemberKind::Counted
        } else {
            MemberKind::Uncounted
        }
    }
}

/// Whether `name` is a keyword whose value JSON-LD 1.1 expansion expands as
/// it expands the value of a term: list and set items, the members of a nest,
/// and the nodes of a graph, of included nodes and of reverse properties.
fn expands_values(name: &str) -> bool {
    matches!(
        Keyword::try_from(name),
        Ok(Keyword::List | Keyword::Set | Keyword::Nest | Keyword::Graph | Keyword::Included | Keyword::Reverse)
    )
}

#[cfg(test)]
mod tests {
    use crate::literal_values::{ListedValue, count_literal, count_literal_under};
    use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueLimit, ValueCensusError, ValueTally};
    use std::num::NonZeroUsize;

    fn counted(text: &str) -> usize {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        count_literal(&tally, text).expect("a countable literal");
        tally.counted().get()
    }

    /// The count of `text` written as `listed`, `a` a term with a `@list`
    /// container.
    fn counted_under_list_term_a(text: &str, listed: ListedValue) -> usize {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        count_literal_under(&tally, text, listed, |term| term == "a").expect("a countable literal");
        tally.counted().get()
    }

    /// JSON-LD 1.1 expansion makes the value of a `@list` term one list
    /// object and every array inside a list a list of its own, each counted
    /// once, empty or not.
    #[test]
    fn every_list_a_list_term_makes_counts_once() {
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"a":[[],[],[]]}"#, ListedValue::Plain), 5);
        pretty_assertions::assert_eq!(counted(r#"{"a":[[],[],[]]}"#), 1);
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"a":5}"#, ListedValue::Plain), 3);
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"a":{"b":1}}"#, ListedValue::Plain), 4);
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"b":[[],[]]}"#, ListedValue::Plain), 1);
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"b":{"a":[[[]]]}}"#, ListedValue::Plain), 5);
        pretty_assertions::assert_eq!(counted_under_list_term_a(r#"{"@list":[[],[]]}"#, ListedValue::Plain), 3);
        pretty_assertions::assert_eq!(counted_under_list_term_a("[[1],[2]]", ListedValue::UnderListTerm), 5);
        pretty_assertions::assert_eq!(counted_under_list_term_a("[[1],[2]]", ListedValue::Plain), 2);
    }

    #[test]
    fn a_scalar_is_one_value_and_null_is_none() {
        for (text, values) in [("1", 1), ("-1", 1), ("\"a\"", 1), ("true", 1), ("1.5", 1), ("-1.5", 1), ("null", 0)] {
            pretty_assertions::assert_eq!(counted(text), values, "{text}");
        }
    }

    #[test]
    fn an_array_is_the_values_of_its_elements() {
        pretty_assertions::assert_eq!(counted("[1,2,[3,4],null]"), 4);
        pretty_assertions::assert_eq!(counted("[]"), 0);
    }

    #[test]
    fn an_object_is_one_value_plus_the_values_of_its_terms() {
        pretty_assertions::assert_eq!(counted(r#"{"a":[1,2],"b":"x"}"#), 4);
        pretty_assertions::assert_eq!(counted("{}"), 0);
    }

    #[test]
    fn a_keyword_holding_what_expansion_keeps_is_not_counted_by_value() {
        pretty_assertions::assert_eq!(counted(r#"{"@value":5,"@type":"T"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@id":"urn:a"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@value":[1,2,3],"@type":"@json"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@value":"a","@language":"en","@direction":"ltr"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@foo":[1,2,3]}"#), 1);
    }

    /// JSON-LD 1.1 expansion expands list and set items, the members of a
    /// nest and the nodes of a graph, of included nodes and of reverse
    /// properties as it expands the value of a term.
    #[test]
    fn a_keyword_whose_value_expansion_expands_is_counted_like_a_term() {
        pretty_assertions::assert_eq!(counted(r#"{"@list":[1,2,3],"a":[1]}"#), 5);
        pretty_assertions::assert_eq!(counted(r#"{"@set":[1,2,3]}"#), 4);
        pretty_assertions::assert_eq!(counted(r#"{"@nest":{"a":[1,2]}}"#), 4);
        pretty_assertions::assert_eq!(counted(r#"{"@graph":[{"a":1}]}"#), 3);
        pretty_assertions::assert_eq!(counted(r#"{"@included":[{"a":1}]}"#), 3);
        pretty_assertions::assert_eq!(counted(r#"{"@reverse":{"p":{"a":1}}}"#), 4);
    }

    #[test]
    fn a_number_past_every_machine_number_is_one_value() {
        pretty_assertions::assert_eq!(counted("123456789012345678901234567890"), 1);
        pretty_assertions::assert_eq!(counted("[123456789012345678901234567890,1.0000000000000000000001]"), 2);
    }

    #[test]
    fn a_literal_over_the_limit_is_refused_at_the_first_value_past_it() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::new(3).expect("a positive limit")));
        let refused = count_literal(&tally, "[1,2,3,4,5,6]").expect_err("six values exceed three");
        assert!(matches!(refused, ValueCensusError::OverLimit { .. }), "{refused:?}");
        pretty_assertions::assert_eq!(tally.counted().get(), 4);
    }

    #[test]
    fn a_literal_at_the_limit_is_admitted() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::new(3).expect("a positive limit")));
        count_literal(&tally, "[1,2,3]").expect("three values within three");
    }

    #[test]
    fn a_text_that_is_no_json_is_a_syntax_failure() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        let refused = count_literal(&tally, "[1,").expect_err("truncated");
        assert!(matches!(refused, ValueCensusError::Syntax(_)), "{refused:?}");
    }
}
