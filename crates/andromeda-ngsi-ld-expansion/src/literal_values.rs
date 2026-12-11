//! Counting the values of a JSON literal a Property carries, without the
//! request's context.
//!
//! The count is a lower bound of what the document census counts for the
//! literal, whatever the context expands it under: a scalar is one value, an
//! array is the values of its elements, a non-empty object is one value plus the
//! values of its members that are no keyword. A keyword member (`@value`,
//! `@id`, `@type`, ...) is not descended into, because the census counts a
//! value object or a node once however many keywords it holds. The count is
//! taken from the text token by token, so nothing is built and a literal far
//! over the limit is refused at the first value past it.

use crate::error::ExpansionError;
use andromeda_ngsi_ld_number::json_value::{
    json_tokens::{JsonToken, JsonTokens},
    value_census::ValueTally,
};
use andromeda_ngsi_ld_representation::payload_budget::PayloadBudgetExceeded;

/// The innermost container open around the count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenContainer {
    /// An array, whose elements are counted.
    Array,
    /// An object, counted once with its first member; `counted` once it is.
    Object {
        /// Whether the object was counted.
        counted: bool,
    },
}

/// Count the values of the JSON `text` into `tally`.
///
/// # Errors
///
/// Returns [`PayloadBudgetExceeded::EntityJsonValues`] once the tally passes
/// its limit, and [`ExpansionError::CompactDocument`] for a text that is no
/// JSON.
pub(crate) fn count_literal(tally: &ValueTally, text: &str) -> Result<(), ExpansionError> {
    let refused = |_exceeded| ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { limit: tally.limit() });
    let mut tokens = JsonTokens::of_text(text);
    let mut open = Vec::new();
    // The containers open inside the value of a keyword member, which is not
    // counted by value, and whether the next value is such a value.
    let mut passed_over = 0_usize;
    let mut keyword_value = false;
    while let Some(token) = tokens.next_token().map_err(ExpansionError::CompactDocument)? {
        if passed_over > 0 || keyword_value {
            match token {
                JsonToken::ArrayStart | JsonToken::ObjectStart => passed_over += 1,
                JsonToken::ArrayEnd | JsonToken::ObjectEnd => passed_over -= 1,
                JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) | JsonToken::MemberName(_) => {}
            }
            keyword_value = false;
            continue;
        }
        match token {
            JsonToken::ArrayStart => open.push(OpenContainer::Array),
            JsonToken::ObjectStart => open.push(OpenContainer::Object { counted: false }),
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => {
                open.pop();
            }
            JsonToken::MemberName(name) => {
                if let Some(object @ OpenContainer::Object { counted: false }) = open.last_mut() {
                    *object = OpenContainer::Object { counted: true };
                    tally.admit_one().map_err(refused)?;
                }
                keyword_value = name.as_str().starts_with('@');
            }
            JsonToken::Null => {}
            JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) => tally.admit_one().map_err(refused)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{error::ExpansionError, literal_values::count_literal};
    use andromeda_ngsi_ld_number::json_value::value_census::{JsonValueLimit, ValueTally};
    use andromeda_ngsi_ld_representation::payload_budget::PayloadBudgetExceeded;
    use std::num::NonZeroUsize;

    fn counted(text: &str) -> usize {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        count_literal(&tally, text).expect("a countable literal");
        tally.counted().get()
    }

    #[test]
    fn a_scalar_is_one_value_and_null_is_none() {
        for (text, values) in [("1", 1), ("\"a\"", 1), ("true", 1), ("1.5", 1), ("null", 0)] {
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
    fn a_keyword_member_is_not_counted_by_value() {
        pretty_assertions::assert_eq!(counted(r#"{"@value":5,"@type":"T"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@id":"urn:a"}"#), 1);
        pretty_assertions::assert_eq!(counted(r#"{"@list":[1,2,3],"a":[1]}"#), 2);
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
        assert!(
            matches!(refused, ExpansionError::PayloadBudget(PayloadBudgetExceeded::EntityJsonValues { .. })),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(tally.counted().get(), 4);
    }

    #[test]
    fn a_literal_at_the_limit_is_admitted() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::new(3).expect("a positive limit")));
        count_literal(&tally, "[1,2,3]").expect("three values within three");
    }

    #[test]
    fn a_text_that_is_no_json_is_a_compact_document_failure() {
        let tally = ValueTally::new(JsonValueLimit::new(NonZeroUsize::MAX));
        let refused = count_literal(&tally, "[1,").expect_err("truncated");
        assert!(matches!(refused, ExpansionError::CompactDocument(_)), "{refused:?}");
    }
}
