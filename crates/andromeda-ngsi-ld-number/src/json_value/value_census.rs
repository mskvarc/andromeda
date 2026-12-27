//! Counting the JSON values of a text before it becomes a tree.
//!
//! A parsed JSON document costs memory per value, not per byte: a 28 MB body of
//! short numbers is several million values, and every later representation of
//! it (the parsed tree, its typed decode, its JSON-LD expansion) multiplies
//! that count. IETF RFC 8259 section 9 lets an implementation "set limits on
//! the size of texts that it accepts", and the census is how such a limit is
//! taken without building anything: it reads the text token by token
//! ([`JsonTokens`]) and stops the moment the count passes the limit.
//!
//! The census refuses every text the token reader refuses for its syntax
//! (malformed JSON, trailing content, nesting past
//! [`JSON_NESTING_LIMIT`](crate::json_value::JSON_NESTING_LIMIT)), and counts
//! every number once whatever its spelling.
//!
//! The running [`ValueTally`] is public, and counts one whole value of a token
//! reader with [`ValueTally::count_value`], so a census that counts part of a
//! text differently, such as the positions of a geometry, counts the rest of
//! it exactly as this one does.

use crate::json_value::{json_error_text::JsonErrorText, json_tokens::JsonTokens};
use derive_more::Display;
use std::{cell::Cell, num::NonZeroUsize};
use thiserror::Error;

/// The most JSON values one text may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Display)]
#[display("{_0}")]
pub struct JsonValueLimit(NonZeroUsize);

impl JsonValueLimit {
    /// A limit of `values` JSON values.
    #[must_use]
    pub const fn new(values: NonZeroUsize) -> JsonValueLimit {
        JsonValueLimit(values)
    }

    /// The number of values the limit admits.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

/// How many JSON values a text holds: every scalar, array and object, each
/// counted once, member names not counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Display)]
#[display("{_0}")]
pub struct JsonValueCount(usize);

impl JsonValueCount {
    /// A count of `values` JSON values.
    #[must_use]
    pub const fn new(values: usize) -> JsonValueCount {
        JsonValueCount(values)
    }

    /// The number of values counted.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Why a text's values could not be counted within a limit.
#[derive(Debug, Error)]
pub enum ValueCensusError {
    /// The text holds more JSON values than the limit admits; counting stopped
    /// at the first value past it.
    #[error("the JSON text holds more than {limit} JSON values")]
    OverLimit {
        /// The limit the text exceeds.
        limit: JsonValueLimit,
    },
    /// The text is not one well-formed JSON value within the nesting the
    /// broker admits.
    #[error("{}", JsonErrorText::new(.0))]
    Syntax(#[from] sonic_rs::Error),
}

/// Count the JSON values of `text`, refusing it as soon as the count passes
/// `limit`.
///
/// No value is built: the count is the only state the walk keeps.
///
/// # Errors
///
/// Returns [`ValueCensusError::OverLimit`] once the text is found to hold more
/// than `limit` values, and [`ValueCensusError::Syntax`] for a text the token
/// reader refuses, trailing content included.
pub fn count_values_within(text: &[u8], limit: JsonValueLimit) -> Result<JsonValueCount, ValueCensusError> {
    let tally = ValueTally::new(limit);
    let mut tokens = JsonTokens::new(text);
    while let Some(token) = tokens.next_token()? {
        if token.begins_value() {
            tally
                .admit_one()
                .map_err(|ValueLimitExceeded { limit }| ValueCensusError::OverLimit { limit })?;
        }
    }
    Ok(tally.counted())
}

/// One value more than a census's limit admits was counted.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("the JSON text holds more than {limit} JSON values")]
pub struct ValueLimitExceeded {
    /// The limit the count passed.
    pub limit: JsonValueLimit,
}

/// The running count of one census, shared by every walk that counts into it.
#[derive(Debug)]
pub struct ValueTally {
    /// Values counted so far.
    counted: Cell<usize>,
    /// The most values the text may hold.
    limit: JsonValueLimit,
    /// Whether a count passed the limit, which tells a walk aborted for it
    /// apart from one aborted for a syntax error.
    exceeded: Cell<bool>,
}

impl ValueTally {
    /// A tally of no values under `limit`.
    #[must_use]
    pub const fn new(limit: JsonValueLimit) -> ValueTally {
        ValueTally {
            counted: Cell::new(0),
            limit,
            exceeded: Cell::new(false),
        }
    }

    /// Count one value.
    ///
    /// # Errors
    ///
    /// Returns [`ValueLimitExceeded`] once the count passes the limit, and on
    /// every count after it.
    pub fn admit_one(&self) -> Result<(), ValueLimitExceeded> {
        self.admit(1)
    }

    /// Count `values` values at once, as `values` calls of
    /// [`ValueTally::admit_one`] would.
    ///
    /// # Errors
    ///
    /// Returns [`ValueLimitExceeded`] once the count passes the limit, and on
    /// every count after it.
    pub fn admit(&self, values: usize) -> Result<(), ValueLimitExceeded> {
        let counted = self.counted.get().saturating_add(values);
        self.counted.set(counted);
        if counted > self.limit.get() {
            self.exceeded.set(true);
            return Err(ValueLimitExceeded { limit: self.limit });
        }
        Ok(())
    }

    /// Count the next whole value `tokens` reads: the value and every value
    /// below it, member names not counted. A reader at the end of its text
    /// has nothing left to count.
    ///
    /// # Errors
    ///
    /// Returns [`ValueCensusError::OverLimit`] at the first value past the
    /// limit, before the rest of the value is read, and
    /// [`ValueCensusError::Syntax`] for text the reader refuses.
    pub fn count_value(&self, tokens: &mut JsonTokens<'_>) -> Result<(), ValueCensusError> {
        let floor = tokens.depth();
        while let Some(token) = tokens.next_token()? {
            if token.begins_value() {
                self.admit_one().map_err(|ValueLimitExceeded { limit }| ValueCensusError::OverLimit { limit })?;
            }
            if tokens.depth() == floor {
                break;
            }
        }
        Ok(())
    }

    /// Forget what was counted, so the next part of a document is held to the
    /// limit on its own.
    pub fn restart(&self) {
        self.counted.set(0);
        self.exceeded.set(false);
    }

    /// The values counted so far.
    #[must_use]
    pub const fn counted(&self) -> JsonValueCount {
        JsonValueCount(self.counted.get())
    }

    /// Whether a count passed the limit.
    #[must_use]
    pub const fn exceeded(&self) -> bool {
        self.exceeded.get()
    }

    /// The limit the tally counts against.
    #[must_use]
    pub const fn limit(&self) -> JsonValueLimit {
        self.limit
    }
}

#[cfg(test)]
mod tests {
    use crate::json_value::{
        JSON_NESTING_LIMIT,
        json_tokens::JsonTokens,
        reader_tokens::{RAW_NUMBER_TOKEN, RAW_VALUE_TOKEN},
        value_census::{JsonValueCount, JsonValueLimit, ValueCensusError, ValueLimitExceeded, ValueTally, count_values_within},
    };
    use sonic_rs::{JsonContainerTrait, Value};
    use std::num::NonZeroUsize;

    /// A limit of `values`.
    fn limit(values: usize) -> JsonValueLimit {
        JsonValueLimit::new(NonZeroUsize::new(values).expect("a positive test limit"))
    }

    /// The count of `text` under a limit it cannot reach.
    fn counted(text: &[u8]) -> usize {
        count_values_within(text, limit(usize::MAX)).expect("a countable text").get()
    }

    #[test]
    fn a_scalar_document_is_one_value() {
        pretty_assertions::assert_eq!(count_values_within(b"42", limit(10)).expect("countable"), JsonValueCount::new(1));
        for scalar in [&b"true"[..], b"null", b"\"text\"", b"-7", b"0.5"] {
            pretty_assertions::assert_eq!(counted(scalar), 1, "{}", String::from_utf8_lossy(scalar));
        }
    }

    #[test]
    fn an_array_counts_itself_and_each_element() {
        pretty_assertions::assert_eq!(counted(b"[1,2,3]"), 4);
        pretty_assertions::assert_eq!(counted(b"[]"), 1);
    }

    #[test]
    fn an_object_counts_itself_and_each_member_value() {
        pretty_assertions::assert_eq!(counted(b"{\"a\":1,\"b\":[2,3]}"), 5);
        pretty_assertions::assert_eq!(counted(b"{}"), 1);
    }

    /// A number counts once whatever its spelling, including spellings no
    /// double holds.
    #[test]
    fn a_decimal_counts_once_like_an_integer() {
        pretty_assertions::assert_eq!(counted(b"[0.1,1e-400,7,1e400,-0]"), 6);
        pretty_assertions::assert_eq!(counted(b"{\"n\":18446744073709551616}"), 2);
    }

    /// A member named like a token the JSON reader reserves for text it
    /// carries as written is an ordinary member.
    #[test]
    fn a_member_named_like_a_reader_token_is_an_ordinary_member() {
        for token in [RAW_NUMBER_TOKEN, RAW_VALUE_TOKEN] {
            pretty_assertions::assert_eq!(counted(format!(r#"{{"{token}":"5"}}"#).as_bytes()), 2);
            pretty_assertions::assert_eq!(counted(format!(r#"{{"a":1,"{token}":"5"}}"#).as_bytes()), 3);
        }
    }

    #[test]
    fn the_census_stops_at_the_first_value_past_the_limit() {
        let refused = count_values_within(b"[1,2,3,4]", limit(3)).expect_err("four values exceed three");
        assert!(
            matches!(refused, ValueCensusError::OverLimit { limit: refused_at } if refused_at == limit(3)),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(refused.to_string(), "the JSON text holds more than 3 JSON values");
    }

    /// The count stops before a later syntax error is reached: what decides is
    /// the first of the two the reader meets.
    #[test]
    fn a_text_past_the_limit_is_refused_before_its_later_syntax_error() {
        let refused = count_values_within(b"[1,2,3,4,", limit(3)).expect_err("refused");
        assert!(matches!(refused, ValueCensusError::OverLimit { .. }), "{refused:?}");
    }

    #[test]
    fn a_document_exactly_at_the_limit_is_admitted() {
        pretty_assertions::assert_eq!(count_values_within(b"[1,2]", limit(3)).expect("admitted").get(), 3);
    }

    #[test]
    fn malformed_json_is_a_syntax_error() {
        for text in [&b"[1,"[..], b"{\"a\"}", b"", b"nul"] {
            let refused = count_values_within(text, limit(10)).expect_err("malformed");
            assert!(matches!(refused, ValueCensusError::Syntax(_)), "{}: {refused:?}", String::from_utf8_lossy(text));
        }
    }

    /// The deepest nesting the broker admits is counted, and one container
    /// more is refused as a syntax error.
    #[test]
    fn nesting_at_the_broker_limit_is_counted_and_one_more_is_refused() {
        let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        pretty_assertions::assert_eq!(counted(nested(JSON_NESTING_LIMIT).as_bytes()), JSON_NESTING_LIMIT);
        let refusal = count_values_within(nested(JSON_NESTING_LIMIT + 1).as_bytes(), limit(usize::MAX)).expect_err("one past the limit");
        assert!(matches!(refusal, ValueCensusError::Syntax(_)), "{refusal:?}");
    }

    #[test]
    fn the_census_counts_a_whole_value_of_a_token_reader_and_stops_there() {
        let tally = ValueTally::new(limit(usize::MAX));
        let mut tokens = JsonTokens::new(br#"[{"a":[1,2]},3]"#);
        assert!(matches!(tokens.next_token(), Ok(Some(_))));
        tally.count_value(&mut tokens).expect("the first element");
        pretty_assertions::assert_eq!(tally.counted().get(), 4);
        tally.count_value(&mut tokens).expect("the second element");
        pretty_assertions::assert_eq!(tally.counted().get(), 5);
    }

    #[test]
    fn a_tally_refuses_every_count_past_its_limit() {
        let tally = ValueTally::new(limit(2));
        assert!(tally.admit_one().is_ok() && tally.admit_one().is_ok());
        pretty_assertions::assert_eq!(tally.admit_one(), Err(ValueLimitExceeded { limit: limit(2) }));
        assert!(tally.exceeded());
        pretty_assertions::assert_eq!(tally.counted().get(), 3);
    }

    #[test]
    fn a_tally_counts_several_values_at_once_up_to_its_limit() {
        let tally = ValueTally::new(limit(5));
        assert!(tally.admit(3).is_ok() && tally.admit(2).is_ok());
        assert!(!tally.exceeded());
        pretty_assertions::assert_eq!(tally.admit(1), Err(ValueLimitExceeded { limit: limit(5) }));
        assert!(tally.exceeded());
    }

    #[test]
    fn a_tally_refuses_a_batch_that_passes_the_limit_and_does_not_overflow() {
        let tally = ValueTally::new(limit(5));
        pretty_assertions::assert_eq!(tally.admit(usize::MAX), Err(ValueLimitExceeded { limit: limit(5) }));
        pretty_assertions::assert_eq!(tally.admit(usize::MAX), Err(ValueLimitExceeded { limit: limit(5) }));
    }

    #[test]
    fn a_restarted_tally_admits_as_many_values_again() {
        let tally = ValueTally::new(limit(3));
        pretty_assertions::assert_eq!(tally.admit(4), Err(ValueLimitExceeded { limit: limit(3) }));
        tally.restart();
        assert!(!tally.exceeded());
        pretty_assertions::assert_eq!(tally.admit(3), Ok(()));
        pretty_assertions::assert_eq!(tally.counted().get(), 3);
    }

    #[test]
    fn trailing_content_is_a_syntax_error() {
        let refused = count_values_within(b"1 2", limit(10)).expect_err("trailing content");
        assert!(matches!(refused, ValueCensusError::Syntax(_)), "{refused:?}");
    }

    #[test]
    fn strings_and_keys_count_as_one_value_each_whatever_their_length() {
        let long = format!("\"{}\"", "x".repeat(1 << 20));
        pretty_assertions::assert_eq!(counted(long.as_bytes()), 1);
        let keyed = format!("{{\"{}\":1}}", "k".repeat(1 << 16));
        pretty_assertions::assert_eq!(counted(keyed.as_bytes()), 2);
    }

    /// The census agrees with a count taken over the parsed tree.
    #[test]
    fn the_census_matches_a_count_of_the_parsed_tree() {
        fn tree_count(value: &Value) -> usize {
            let below: usize = if let Some(items) = value.as_array() {
                items.iter().map(tree_count).sum()
            } else if let Some(members) = value.as_object() {
                members.iter().map(|(_, member)| tree_count(member)).sum()
            } else {
                0
            };
            1 + below
        }
        let text = br#"{"id":"urn:ngsi-ld:T:1","type":"T","location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[[[0.5,1.25],[2,3],[4.5,-6.75],[0.5,1.25]]]}},"n":{"type":"Property","value":[1,2.5,null,true,"x",{"a":[]}]}}"#;
        let tree: Value = sonic_rs::from_slice(text).expect("valid JSON");
        pretty_assertions::assert_eq!(counted(text), tree_count(&tree));
    }
}
