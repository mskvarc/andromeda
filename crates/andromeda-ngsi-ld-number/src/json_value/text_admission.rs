//! Admitting a request's JSON text before anything is built from it: no number
//! outside the supported range, no string or member name the broker cannot
//! hold, no repeated member name, no nesting past the broker's limit, and no
//! more values than the request may hold.
//!
//! A request decoded straight from its text into a domain type has no tree to
//! walk, and many of its numbers (the ordinates of a geometry, a typed
//! member) never become a JSON number again. One walk reads the text token by
//! token and refuses the first number [`JsonNumber`](crate::JsonNumber) cannot
//! hold, at its RFC 6901 location.
//!
//! A string or a member name holding a character the broker cannot hold
//! ([`held_text`](crate::held_text)) is refused at its location too. Every
//! request body, every item of a batch and every element a peer sends is read
//! by this walk, so no reader of a client's JSON needs a check of its own.
//!
//! An object naming one member twice is refused as well, at the location of
//! the repeated member: IETF RFC 8259 section 4 asks member names within an
//! object to be unique and leaves the meaning of a repeated one undefined,
//! while the readers of a request text each keep a different one of the two.
//! The names are already read by this walk, so a request text is checked for
//! repeats in the pass that checks its numbers, and no reader of it can
//! disagree with another about which value a repeated name carries.
//!
//! A text nesting more than
//! [`JSON_NESTING_LIMIT`](crate::json_value::JSON_NESTING_LIMIT) containers is
//! refused for its syntax where the container past the limit opens, so every
//! reader of an admitted text can decode, store and write it back.
//!
//! A request held to a value limit has its values counted in the same pass,
//! as the [value census](crate::json_value::value_census) counts them, and the
//! walk stops at the first value past the limit, whatever it refused before.
//! What else a reader needs of the text before it is decoded it learns from
//! the same walk, as a [`TextObserver`], so a request body is read once before
//! it is decoded.
//!
//! The walk reads the whole text even after a refusal, so a text that is not
//! JSON at all is refused for its syntax, which a parse of it refuses first.
//!
//! A text whose root is an array of documents, each refused on its own (the
//! body of a batch), is admitted item by item in the same one walk
//! ([`admit_json_items_within`]): the first refusal inside each item is kept
//! for that item and located within it, as a walk over the item alone locates
//! it, while its syntax, its nesting and its values are judged over the whole
//! text.

use crate::{
    JsonNumberError,
    held_text::UnholdableCharacter,
    json_value::{
        admission_walk::{walk_items, walk_text},
        json_error_text::JsonErrorText,
        json_pointer::JsonPointer,
        text_observer::{ItemsObserver, TextObserver},
        value_census::{JsonValueLimit, ValueLimitExceeded, ValueTally},
    },
};
use thiserror::Error;

/// A rejected JSON number and its JSON Pointer location.
#[derive(Debug, Error)]
#[error("the JSON number at {path} is refused: {source}")]
pub struct JsonNumberPathError {
    /// JSON Pointer locating the rejected member.
    pub path: JsonPointer,
    /// The exact-number syntax or supported-range failure.
    #[source]
    pub source: JsonNumberError,
}

/// Why a request's JSON text is refused.
#[derive(Debug, Error)]
pub enum JsonTextRefusal {
    /// The text holds a number outside the supported range, at this location.
    #[error(transparent)]
    OutOfRange(#[from] JsonNumberPathError),
    /// A string, or the name of a member, holds a character the broker cannot
    /// hold, at this location.
    #[error("the {} at {path} is refused: {source}", .site)]
    Unholdable {
        /// JSON Pointer locating the string, or the member whose name it is.
        path: JsonPointer,
        /// Whether the string is a value or a member name.
        site: TextSite,
        /// The character the broker cannot hold.
        #[source]
        source: UnholdableCharacter,
    },
    /// An object names one member twice; the location is the repeated member,
    /// the second of the two.
    #[error("the member at {path} is named twice in its object, and IETF RFC 8259 section 4 asks the member names of an object to be unique")]
    DuplicateMember {
        /// JSON Pointer locating the repeated member.
        path: JsonPointer,
    },
    /// The text is not one well-formed JSON value, or nests more containers
    /// than the broker admits.
    #[error("{}", JsonErrorText::new(.0))]
    Syntax(#[from] sonic_rs::Error),
}

/// Where in a JSON text a refused string stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, derive_more::Display)]
pub enum TextSite {
    /// A string value.
    #[display("string")]
    Value,
    /// The name of a member.
    #[display("name of the member")]
    MemberName,
}

/// Why a request text held to a value limit is refused.
#[derive(Debug, Error)]
pub enum LimitedTextRefusal {
    /// The text holds more JSON values than the limit admits; the walk stopped
    /// at the first value past it.
    #[error(transparent)]
    OverLimit(#[from] ValueLimitExceeded),
    /// The text is refused as [`admit_json_text`] refuses it.
    #[error(transparent)]
    Refused(#[from] JsonTextRefusal),
}

/// Why a text admitted item by item is refused as a whole.
#[derive(Debug, Error)]
pub enum ItemsTextRefusal {
    /// The text holds more JSON values than the limit admits; the walk stopped
    /// at the first value past it.
    #[error(transparent)]
    OverLimit(#[from] ValueLimitExceeded),
    /// The text is not one well-formed JSON value, or nests more containers
    /// than the broker admits.
    #[error("{}", JsonErrorText::new(.0))]
    Syntax(#[from] sonic_rs::Error),
}

/// Admit a JSON text: refuse one holding a number outside the supported range,
/// a string or member name the broker cannot hold, or an object that names one
/// member twice.
///
/// # Errors
///
/// Returns [`JsonTextRefusal::Syntax`] for a text the token reader refuses,
/// trailing content and nesting past the broker's limit included, and
/// otherwise the first refusal in document order:
/// [`JsonTextRefusal::OutOfRange`] locating a number that lies outside the
/// supported range, [`JsonTextRefusal::Unholdable`] locating a string or
/// member name the broker cannot hold, or [`JsonTextRefusal::DuplicateMember`]
/// locating a repeated member.
pub fn admit_json_text(text: &[u8]) -> Result<(), JsonTextRefusal> {
    walk_text(text, None, &mut ())
}

/// Admit a JSON text as [`admit_json_text`] does, telling `observer` what the
/// walk reads.
///
/// # Errors
///
/// As [`admit_json_text`].
pub fn admit_observed_json_text<'de, O: TextObserver<'de>>(text: &'de [u8], observer: &mut O) -> Result<(), JsonTextRefusal> {
    walk_text(text, None, observer)
}

/// Admit a JSON text as [`admit_observed_json_text`] does, its values counted
/// against `limit` in the same pass.
///
/// # Errors
///
/// Returns [`LimitedTextRefusal::OverLimit`] once the text is found to hold
/// more than `limit` values, before a later syntax error and whatever the walk
/// refused before, and otherwise [`LimitedTextRefusal::Refused`] with the
/// refusal of [`admit_json_text`].
pub fn admit_json_text_within<'de, O: TextObserver<'de>>(text: &'de [u8], limit: JsonValueLimit, observer: &mut O) -> Result<(), LimitedTextRefusal> {
    let tally = ValueTally::new(limit);
    match walk_text(text, Some(&tally), observer) {
        Err(_aborted) if tally.exceeded() => Err(LimitedTextRefusal::OverLimit(ValueLimitExceeded { limit })),
        admitted => Ok(admitted?),
    }
}

/// Admit a JSON text item by item, its values counted against `limit` when
/// one is given: tell `observer` of its root and, when the root is an array,
/// hand it each item with the first refusal [`admit_json_text`] gives the item
/// alone, located within the item.
///
/// # Errors
///
/// Returns [`ItemsTextRefusal::OverLimit`] once the text is found to hold more
/// than `limit` values, before a later syntax error and whatever the walk
/// refused inside an item before, and [`ItemsTextRefusal::Syntax`] for a text
/// the token reader refuses, trailing content and nesting past the broker's
/// limit counted from the root of the text included. An item refused for
/// anything else is told as refused, and the text is admitted.
pub fn admit_json_items_within<'de, O: ItemsObserver<'de>>(text: &'de [u8], limit: Option<JsonValueLimit>, observer: &mut O) -> Result<(), ItemsTextRefusal> {
    let tally = limit.map(ValueTally::new);
    walk_items(text, tally.as_ref(), observer).map_err(|aborted| match (limit, tally.as_ref().is_some_and(ValueTally::exceeded)) {
        (Some(limit), true) => ItemsTextRefusal::OverLimit(ValueLimitExceeded { limit }),
        (Some(_) | None, false) | (None, true) => ItemsTextRefusal::Syntax(aborted),
    })
}

#[cfg(test)]
mod item_tests;

#[cfg(test)]
mod tests {
    use crate::json_value::{
        JSON_NESTING_LIMIT,
        reader_tokens::{RAW_NUMBER_TOKEN, RAW_VALUE_TOKEN},
        text_admission::{JsonTextRefusal, LimitedTextRefusal, TextSite, admit_json_text, admit_json_text_within, admit_observed_json_text},
        text_observer::{JsonValueKind, MemberValue, TextLocation, TextObserver},
        value_census::{JsonValueLimit, count_values_within},
    };
    use std::num::NonZeroUsize;

    /// The refusal the text walk gives for `text`, rendered.
    fn text_refusal(text: &str) -> Option<String> {
        match admit_json_text(text.as_bytes()) {
            Ok(()) => None,
            Err(JsonTextRefusal::OutOfRange(refused)) => Some(refused.to_string()),
            Err(refused @ (JsonTextRefusal::Syntax(_) | JsonTextRefusal::Unholdable { .. } | JsonTextRefusal::DuplicateMember { .. })) => {
                panic!("{text}: unexpected refusal {refused}")
            }
        }
    }
    #[test]
    fn a_text_of_supported_numbers_passes() {
        for text in [
            r#"{"a":[1,-2,0.5,1e-7,-2.5E-400,18446744073709551616,1.234567890123456789e20,-0]}"#,
            "42",
            "[]",
            r#"{"id":"urn:ngsi-ld:T:1","n":{"type":"Property","value":[21.5,"x",null,true,{}]}}"#,
        ] {
            assert!(admit_json_text(text.as_bytes()).is_ok(), "{text}");
        }
    }

    /// A number outside the supported range is refused at its RFC 6901
    /// location, with the member names escaped.
    #[test]
    fn an_out_of_range_number_is_refused_at_its_json_pointer_naming_the_broken_limit() {
        for (text, location, limit) in [
            (
                r#"{"property":{"value":[0,{"too/large":1e-16384}]}}"#,
                "/property/value/1/too~1large",
                "16383 digits after",
            ),
            ("1e-16384", "/", "16383 digits after"),
            (r#"{"a~b":{"c/d~":[1,2,1e-16384]}}"#, "/a~0b/c~1d~0/2", "16383 digits after"),
            (
                r#"{"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[1e200000,2]}}}"#,
                "/location/value/coordinates/0",
                "131072 digits before",
            ),
            (r#"[{"id":"x"},{"n":[[1e140000]]}]"#, "/1/n/0/0", "131072 digits before"),
        ] {
            let refused = text_refusal(text).unwrap_or_else(|| panic!("{text}: accepted"));
            pretty_assertions::assert_eq!(
                refused,
                format!(
                    "the JSON number at {location} is refused: the number needs more than {limit} the decimal point; Andromeda stores numbers of at most 131072 digits before and 16383 digits after it"
                ),
                "{text}"
            );
        }
    }

    /// A text that is not JSON is refused for its syntax even when a number
    /// before the fault is out of range, as a parse of it would refuse it.
    #[test]
    fn a_syntax_error_after_an_out_of_range_number_is_a_syntax_error() {
        assert!(matches!(admit_json_text(b"[1e-16384,"), Err(JsonTextRefusal::Syntax(_))));
        assert!(matches!(admit_json_text(b"[1] x"), Err(JsonTextRefusal::Syntax(_))));
    }

    /// A number no double holds is admitted by its exact value.
    #[test]
    fn a_number_past_a_double_is_admitted_by_its_exact_value() {
        for text in ["1e400", "[-1e400,123456789012345678901234567890]", r#"{"n":-0}"#] {
            assert!(admit_json_text(text.as_bytes()).is_ok(), "{text}");
        }
    }

    /// The deepest nesting the broker admits passes; one container more is a
    /// syntax error.
    #[test]
    fn nesting_past_the_broker_limit_is_a_syntax_error() {
        let nested = |depth: usize| format!("{}{}", r#"{"a":["#.repeat(depth / 2), "]}".repeat(depth / 2));
        assert!(admit_json_text(nested(JSON_NESTING_LIMIT - 1).as_bytes()).is_ok());
        let arrays = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(admit_json_text(arrays(JSON_NESTING_LIMIT).as_bytes()).is_ok());
        assert!(matches!(
            admit_json_text(arrays(JSON_NESTING_LIMIT + 1).as_bytes()),
            Err(JsonTextRefusal::Syntax(_))
        ));
    }

    /// The location of the repeated member of `text`, when it has one.
    fn repeated_member(text: &str) -> Option<String> {
        match admit_json_text(text.as_bytes()) {
            Err(JsonTextRefusal::DuplicateMember { path }) => Some(path.to_string()),
            Ok(()) => None,
            Err(other) => panic!("{text}: unexpected refusal {other}"),
        }
    }

    /// RFC 8259 section 4: a member named twice is refused at the repeated
    /// member, at the top level, below an attribute, inside a JSON value, in an
    /// array element, in a subscription and in a batch element.
    #[test]
    fn a_member_named_twice_is_refused_where_it_is_repeated() {
        for (text, location) in [
            (r#"{"id":"urn:ngsi-ld:T:1","id":"urn:ngsi-ld:T:2"}"#, "/id"),
            (
                r#"{"id":"urn:ngsi-ld:T:1","speed":{"type":"Property","value":1},"speed":{"type":"Property","value":2}}"#,
                "/speed",
            ),
            (r#"{"speed":{"type":"Property","value":1,"value":2}}"#, "/speed/value"),
            (r#"{"speed":{"type":"Property","value":{"a":1,"b":{"c":1,"c":2}}}}"#, "/speed/value/b/c"),
            (r#"{"n":{"type":"Property","value":[{"a":1},{"a":1,"a":2}]}}"#, "/n/value/1/a"),
            (
                r#"{"type":"Subscription","notification":{"endpoint":{"uri":"http://a"},"endpoint":{"uri":"http://b"}}}"#,
                "/notification/endpoint",
            ),
            (r#"[{"id":"urn:ngsi-ld:T:1"},{"id":"urn:ngsi-ld:T:2","type":"T","type":"U"}]"#, "/1/type"),
            (r#"{"a~b/c":1,"a~b/c":2}"#, "/a~0b~1c"),
        ] {
            pretty_assertions::assert_eq!(repeated_member(text).as_deref(), Some(location), "{text}");
        }
    }

    /// An object of many members is checked for repeats as a small one is,
    /// whatever its nested objects name.
    #[test]
    fn a_member_repeated_in_an_object_of_many_members_is_refused_where_it_is_repeated() {
        let members: Vec<String> = (0..12).map(|index| format!(r#""m{index}":{{"m{index}":1,"x":[{{"m0":2}}]}}"#)).collect();
        let distinct = format!("{{{}}}", members.join(","));
        assert!(repeated_member(&distinct).is_none(), "{distinct}");
        for (repeat, location) in [("m3", "/m3"), ("m11", "/m11"), ("m0", "/m0")] {
            let text = format!(r#"{{{},"{repeat}":true}}"#, members.join(","));
            pretty_assertions::assert_eq!(repeated_member(&text).as_deref(), Some(location), "{text}");
        }
        let inner = format!(r#"{{"o":{{{},"m5":0}},"m5":1}}"#, members.join(","));
        pretty_assertions::assert_eq!(repeated_member(&inner).as_deref(), Some("/o/m5"));
    }

    /// Objects of more than eight members, nested and side by side, each keep
    /// their own names: a name of a closed object is no repeat in the object
    /// around it or in the next one.
    #[test]
    fn golden_repeats_across_nested_and_neighbouring_objects_of_many_members() {
        let names = |prefix: &str| (0..10).map(|index| format!(r#""{prefix}{index}":{index}"#)).collect::<Vec<_>>().join(",");
        let (a, b) = (names("a"), names("b"));
        let found = [
            format!(r#"{{{a},"in":{{{b}}},"b0":1}}"#),
            format!(r#"{{{a},"in":{{{b}}},"a3":1}}"#),
            format!(r#"{{{a},"in":{{{b},"b9":0}}}}"#),
            format!("[{{{a}}},{{{a}}}]"),
            format!(r#"[{{{a}}},{{{a},"a1":0}}]"#),
            format!(r#"{{{a},"in":[{{{b}}},{{{b}}}],"in2":{{{b}}},"b1":0}}"#),
            format!(r#"{{{a},"a\t":1,"in":{{{b}}},"a\u0009":2}}"#),
            format!(r#"{{"x":{{{a}}},"y":{{{a},"y":{{{b},"a0":{{{a},"a2":5}}}}}}}}"#),
        ]
        .map(|text| repeated_member(&text));
        pretty_assertions::assert_eq!(
            found,
            [
                None,
                Some("/a3".to_owned()),
                Some("/in/b9".to_owned()),
                None,
                Some("/1/a1".to_owned()),
                None,
                Some("/a\t".to_owned()),
                Some("/y/y/a0/a2".to_owned()),
            ]
        );
    }

    /// A name spelled with an escape is the same name as its plain spelling.
    #[test]
    fn a_member_repeated_under_an_escaped_spelling_is_refused() {
        pretty_assertions::assert_eq!(repeated_member(r#"{"a":1,"a":2}"#).as_deref(), Some("/a"));
    }

    /// The same name in two different objects, or once per array element, is no
    /// repeat.
    #[test]
    fn the_same_name_in_different_objects_is_no_repeat() {
        for text in [
            r#"{"a":{"v":1},"b":{"v":2}}"#,
            r#"[{"id":"x"},{"id":"y"}]"#,
            r#"{"a":{"v":1,"w":{"v":2}}}"#,
            r#"{"@context":"c","id":"x","type":"T","n":{"type":"Property","value":1}}"#,
            "{}",
        ] {
            assert!(repeated_member(text).is_none(), "{text}");
        }
    }

    /// The refusal names the member and where it stands.
    #[test]
    fn the_refusal_names_the_repeated_member() {
        let refused = admit_json_text(br#"{"speed":{"value":1,"value":2}}"#).expect_err("a repeat");
        assert!(refused.to_string().contains("/speed/value"), "{refused}");
        assert!(refused.to_string().contains("named twice"), "{refused}");
    }

    /// A number out of range met before the repeat is the first refusal, as the
    /// walk reports in document order.
    #[test]
    fn the_first_refusal_in_document_order_wins() {
        assert!(matches!(admit_json_text(br#"{"a":1e-16384,"b":1,"b":2}"#), Err(JsonTextRefusal::OutOfRange(_))));
        assert!(matches!(
            admit_json_text(br#"{"b":1,"b":2,"a":1e-16384}"#),
            Err(JsonTextRefusal::DuplicateMember { .. })
        ));
    }

    /// A member named like a token the JSON reader reserves for text it
    /// carries as written is an ordinary member, wherever it stands.
    #[test]
    fn a_member_named_like_a_reader_token_is_an_ordinary_member() {
        for token in [RAW_NUMBER_TOKEN, RAW_VALUE_TOKEN] {
            for text in [format!(r#"{{"v":{{"b":1,"{token}":"5"}}}}"#), format!(r#"[{{"{token}":"[1]"}}]"#)] {
                assert!(admit_json_text(text.as_bytes()).is_ok(), "{text}");
            }
        }
    }

    /// The refusal of a text holding U+0000: where, and in what kind of string.
    fn unholdable(text: &str) -> Option<(String, TextSite)> {
        match admit_json_text(text.as_bytes()) {
            Err(JsonTextRefusal::Unholdable { path, site, .. }) => Some((path.to_string(), site)),
            Ok(()) => None,
            Err(other) => panic!("{text}: unexpected refusal {other}"),
        }
    }

    /// U+0000 is refused in a string or a member name at any depth, at its
    /// location: in an entity, a structured value, a list, a language map, a
    /// subscription, a batch item and a hosted `@context`.
    #[test]
    fn u0000_in_a_string_or_a_member_name_is_refused_where_it_stands() {
        for (text, location, site) in [
            (r#"{"name":{"type":"Property","value":"a\u0000b"}}"#, "/name/value", TextSite::Value),
            (r#"{"v":{"value":{"inner":[1,{"deep":"\u0000"}]}}}"#, "/v/value/inner/1/deep", TextSite::Value),
            (r#"{"v":{"value":{"a\u0000":1}}}"#, "/v/value/a\u{0}", TextSite::MemberName),
            (r#"{"l":{"languageMap":{"en":"x\u0000"}}}"#, "/l/languageMap/en", TextSite::Value),
            (r#"{"type":"Subscription","description":"\u0000"}"#, "/description", TextSite::Value),
            (r#"[{"id":"urn:ngsi-ld:T:1"},{"id":"urn:ngsi-ld:T:2","n":"\u0000"}]"#, "/1/n", TextSite::Value),
            (
                r#"{"@context":{"term\u0000":"https://example.org/t"}}"#,
                "/@context/term\u{0}",
                TextSite::MemberName,
            ),
            ("\"\\u0000\"", "/", TextSite::Value),
        ] {
            let (path, refused_site) = unholdable(text).unwrap_or_else(|| panic!("{text}: accepted"));
            pretty_assertions::assert_eq!((path.as_str(), refused_site), (location, site), "{text}");
        }
    }

    /// Every other control character, and `\u0000` spelled with an escaped
    /// reverse solidus, are held as written.
    #[test]
    fn other_control_characters_and_an_escaped_u0000_spelling_are_held() {
        for text in [r#"{"v":"\u0001\u001f\t"}"#, r#"{"v":"\\u0000"}"#, r#"{"\\u0000":1}"#] {
            assert!(unholdable(text).is_none(), "{text}");
        }
    }

    /// A request text that is not UTF-8 is refused for its syntax, wherever
    /// the bytes stand.
    #[test]
    fn a_text_that_is_not_utf8_is_a_syntax_error() {
        for bytes in [&b"{\"a\":\"\xff\"}"[..], b"{\"\xff\":1}", b"[\"x\xc3\"]"] {
            assert!(matches!(admit_json_text(bytes), Err(JsonTextRefusal::Syntax(_))), "{bytes:?}");
        }
    }

    /// The refusal names the location and the character.
    #[test]
    fn the_unholdable_refusal_names_the_location_and_the_character() {
        let refused = admit_json_text(br#"{"name":{"value":"\u0000"}}"#).expect_err("U+0000");
        pretty_assertions::assert_eq!(
            refused.to_string(),
            "the string at /name/value is refused: the text holds the character U+0000, which this broker cannot hold"
        );
    }

    /// A limit of `values`.
    pub(super) fn limit(values: usize) -> JsonValueLimit {
        JsonValueLimit::new(NonZeroUsize::new(values).expect("a positive test limit"))
    }

    /// The outcome of admitting `text` within `values` values, the refusal
    /// rendered.
    fn within(text: &str, values: usize) -> Result<(), String> {
        admit_json_text_within(text.as_bytes(), limit(values), &mut ()).map_err(|refused| match refused {
            LimitedTextRefusal::OverLimit(exceeded) => format!("over {}", exceeded.limit),
            LimitedTextRefusal::Refused(refused) => refused.to_string(),
        })
    }

    /// The census counts what the walk counts: a text holding exactly the
    /// census's count passes at that limit and is refused one below it.
    #[test]
    fn the_walk_counts_every_value_as_the_census_does() {
        for text in [
            r#"{"id":"urn:ngsi-ld:T:1","n":{"type":"Property","value":[1,2.5,null,true,"x",{"a":[]}]}}"#,
            r#"[0.1,1e-400,7,1e400,{"a":"5"}]"#,
            r#"{"@context":["https://example.org/a",{"b":"https://example.org/b"}],"c":{}}"#,
            "42",
        ] {
            let counted = count_values_within(text.as_bytes(), limit(usize::MAX)).expect("countable").get();
            pretty_assertions::assert_eq!(within(text, counted), Ok(()), "{text}");
            if counted > 1 {
                pretty_assertions::assert_eq!(within(text, counted - 1), Err(format!("over {}", counted - 1)), "{text}");
            }
        }
    }

    /// A text past the limit is refused for its size whatever the walk refused
    /// before the limit was passed, and before a later syntax error; a syntax
    /// error before the limit is passed is a syntax error.
    #[test]
    fn the_limit_outranks_every_refusal_but_an_earlier_syntax_error() {
        pretty_assertions::assert_eq!(within(r#"[1e-16384,{"a":1,"a":2},3,4]"#, 4), Err("over 4".to_owned()));
        pretty_assertions::assert_eq!(within("[1,2,3,4,", 3), Err("over 3".to_owned()));
        assert!(matches!(
            admit_json_text_within(b"[1,", limit(10), &mut ()),
            Err(LimitedTextRefusal::Refused(JsonTextRefusal::Syntax(_)))
        ));
        assert!(within(r#"[1e-16384,{"a":1,"a":2}]"#, 10).is_err_and(|refused| refused.starts_with("the JSON number at /0")));
    }

    /// What one walk told an observer, in order.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub(super) struct Told<'t> {
        /// One line per value, member and capture.
        pub(super) lines: Vec<String>,
        /// The members whose values are asked for as written.
        pub(super) capture: &'t [&'t str],
    }

    impl<'de> TextObserver<'de> for Told<'_> {
        fn value(&mut self, location: TextLocation<'_, 'de>, kind: JsonValueKind) {
            self.lines.push(format!("value {} {kind:?}", location.pointer()));
        }

        fn member(&mut self, object: TextLocation<'_, 'de>, name: &str) -> MemberValue {
            self.lines.push(format!("member {} {name}", object.pointer()));
            if self.capture.contains(&name) {
                MemberValue::Captured
            } else {
                MemberValue::Walked
            }
        }

        fn captured(&mut self, object: TextLocation<'_, 'de>, name: &str, written: &'de str) {
            self.lines.push(format!("captured {} {name} {written}", object.pointer()));
        }
    }

    /// The observer is told of each value before what it holds, of each member
    /// of an object at the object's location, and of a number token as a
    /// number, in document order.
    #[test]
    fn an_observer_is_told_of_every_value_and_member_in_document_order() {
        let mut told = Told::default();
        admit_observed_json_text(br#"{"a":[1,0.5],"b~/":{"c":null},"d":{}}"#, &mut told).expect("an admitted text");
        pretty_assertions::assert_eq!(
            told.lines,
            [
                "value / Object",
                "member / a",
                "value /a Array",
                "value /a/0 Number",
                "value /a/1 Number",
                "member / b~/",
                "value /b~0~1 Object",
                "member /b~0~1 c",
                "value /b~0~1/c Null",
                "member / d",
                "value /d Object",
            ]
        );
    }

    /// A captured value is walked, then handed over as written: what it holds
    /// is told, counted and admitted as the rest of the text is.
    #[test]
    fn a_captured_value_is_walked_then_handed_over_as_written() {
        let mut told = Told {
            capture: &["@context", "id"],
            ..Told::default()
        };
        admit_observed_json_text(br#"{"@context": ["x", {"t": 1}] , "id" : "urn:a\u0062", "n": true}"#, &mut told).expect("an admitted text");
        pretty_assertions::assert_eq!(
            told.lines,
            [
                "value / Object",
                "member / @context",
                "value /@context Array",
                "value /@context/0 String",
                "value /@context/1 Object",
                "member /@context/1 t",
                "value /@context/1/t Number",
                r#"captured / @context ["x", {"t": 1}]"#,
                "member / id",
                "value /id String",
                r#"captured / id "urn:a\u0062""#,
                "member / n",
                "value /n Boolean",
            ]
        );
        let mut capturing = Told {
            capture: &["@context"],
            ..Told::default()
        };
        let refused = admit_observed_json_text(br#"{"@context": {"t": 1e-16384}}"#, &mut capturing).expect_err("out of range");
        assert!(refused.to_string().starts_with("the JSON number at /@context/t is refused"), "{refused}");
        let mut counting = Told {
            capture: &["@context"],
            ..Told::default()
        };
        assert!(matches!(
            admit_json_text_within(br#"{"@context": [1, 2, 3]}"#, limit(4), &mut counting),
            Err(LimitedTextRefusal::OverLimit(_))
        ));
    }

    /// A text whose refusal is recorded is walked to its end, so its observer
    /// has seen all of it.
    #[test]
    fn a_refused_text_is_still_told_whole() {
        let mut told = Told::default();
        assert!(admit_observed_json_text(br#"{"a":"\u0000","b":1}"#, &mut told).is_err());
        pretty_assertions::assert_eq!(told.lines.last().map(String::as_str), Some("value /b Number"));
    }
}
