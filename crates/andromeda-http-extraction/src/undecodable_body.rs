//! A request body that does not decode into the type its operation reads it as.
//!
//! A serde failure says what was wrong with a value, never which member held
//! it: an Entity whose `id` is one octet longer than an identifier may be is
//! refused with "an identifier of 1025 bytes exceeds the 1024 bytes an
//! identifier may occupy", leaving the client to find the member itself. A
//! body that failed to decode is therefore decoded once more, on that failure
//! path alone, by a deserializer that tracks the member it is in, so the
//! refusal names it. The second decoding reads the text itself, never a JSON
//! tree built from it, through the same reading the first one read it
//! through. The member is tracked beneath the reading, so the refusal names it
//! as the client wrote it, and above it, as the core member it was read as: a
//! value read apart from the text (the element of a `@set` term, the values of
//! a map term, the value the JSON-LD processor read a member under a term
//! redefining a core term as) is seen above the reading alone, so a failure
//! inside one names the core member ([`MemberPath`]).
//!
//! The second decoding also notes the fault a derived decoding raised on its
//! own (a value none of a member's tokens, a member absent or unknown), so the
//! refusal words it in the members and values of the request. Any other
//! failure is worded by the type that refused the value, without the line and
//! column the reader counted.

use crate::{
    decode_fault::DecodeFault,
    fault_recording::{FaultSlot, Recording},
    member_path::MemberPath,
    request_decode_bounds::RequestDecodeBounds,
};
use andromeda_ngsi_ld_number::json_value::{json_error_text::JsonErrorText, json_text::json_text};
use andromeda_ngsi_ld_representation::{aliased_deserializer::AliasedDeserializer, compact_node::context_reading::ContextReading};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::de::DeserializeOwned;
use serde_path_to_error::{Deserializer as PathTracker, Track};
use sonic_rs::{Deserializer as JsonReader, LazyValue};
use std::collections::BTreeMap;
use thiserror::Error;

/// Why a request body does not decode, and where in it the decoding failed.
#[derive(Debug, Error)]
pub enum UndecodableBody {
    /// The document as a whole has the wrong shape.
    #[error("the request body does not decode: {reason}")]
    Document {
        /// Why it does not decode.
        reason: DecodeReason,
    },
    /// One member of the document does not decode.
    #[error("the request body member '{member}' does not decode: {reason}")]
    Member {
        /// The path of the failing member, such as `id` or `endpoint.uri`.
        member: MemberPath,
        /// Why it does not decode.
        reason: DecodeReason,
    },
}

/// Why a body, or one member of it, does not decode.
#[derive(Debug, Error)]
pub enum DecodeReason {
    /// A refusal the declaration of the type raised on its own.
    #[error(transparent)]
    Declared(DecodeFault),
    /// A refusal of the type that read the value, in its own words.
    #[error("{}", JsonErrorText::without_position(.0))]
    Refused(sonic_rs::Error),
}

impl UndecodableBody {
    /// The failure decoding the admitted body `text` as a `T` through
    /// `reading`, within `decode_bounds` when the stack published them, ended
    /// in with `source`, naming the member it failed at.
    ///
    /// Called only once a decoding has failed. The retracing decode reads the
    /// text the failed one read, through the same reading and within the same
    /// position limit of a geometry, without its top-level `@context` member,
    /// which no decoding reads, so it fails at the same member, and with the
    /// same fault. Its members come in another order, so it notes no member
    /// under a term redefining a core term that it has no reading of: the
    /// failed decoding may never have reached it.
    #[must_use]
    pub fn of_text<T: DeserializeOwned>(
        text: &[u8],
        reading: ContextReading<'_>,
        decode_bounds: Option<RequestDecodeBounds>,
        source: sonic_rs::Error,
    ) -> UndecodableBody {
        // Every text a decoding reached was admitted as UTF-8, so one that is
        // not is no member's failure.
        let Ok(text) = json_text(text) else {
            return UndecodableBody::Document {
                reason: DecodeReason::Refused(source),
            };
        };
        let context_free = without_context(text);
        let mut reader = JsonReader::from_str(context_free.as_deref().unwrap_or(text));
        let mut written = Track::new();
        let mut read = Track::new();
        let slot = FaultSlot::default();
        let tracked = PathTracker::new(Recording::new(&mut reader, &slot), &mut written);
        let aliased = match decode_bounds {
            Some(bounds) => AliasedDeserializer::within(tracked, reading.retracing(), bounds.bounds().geometry_positions()),
            None => AliasedDeserializer::new(tracked, reading.retracing()),
        };
        let retraced = T::deserialize(PathTracker::new(aliased, &mut read));
        let member = MemberPath::joined(&written.path(), &read.path());
        let reason = match slot.fault_reported_by(&source) {
            Some(fault) => DecodeReason::Declared(fault),
            None => DecodeReason::Refused(source),
        };
        match retraced {
            Err(_) if !member.is_empty() => UndecodableBody::Member { member, reason },
            Err(_) | Ok(_) => UndecodableBody::Document { reason },
        }
    }
}

/// The object `text` is, written again without its top-level `@context`
/// member, when it has one.
///
/// Its other members are carried as the slices of text they are, so nothing of
/// the body is built; their order is not kept, which no failing path depends on.
fn without_context(text: &str) -> Option<String> {
    let mut members: BTreeMap<String, LazyValue<'_>> = sonic_rs::from_str(text).ok()?;
    members.remove(keyword::CONTEXT)?;
    sonic_rs::to_string(&members).ok()
}

#[cfg(test)]
mod tests {
    use crate::{
        decode_fault::{DeclaredName, DecodeFault},
        fault_recording::{FaultSlot, Recording},
        undecodable_body::{DecodeReason, UndecodableBody},
    };
    use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
    use andromeda_ngsi_ld_query::defined_token::WrittenWord;
    use andromeda_ngsi_ld_representation::{
        aliased_deserializer::AliasedDeserializer,
        compact_node::context_reading::ContextReading,
        container_terms::{ContainerTerms, TermContainer},
        core_term_aliases::CoreTermAliases,
        held_member::{HeldMember, HeldReading, MemberHolding},
        redefining_term::RedefiningTerm,
    };
    use serde::{Deserialize, de::DeserializeOwned};
    use serde_path_to_error::{Deserializer as PathTracker, Track};
    use sonic_rs::Deserializer as JsonReader;
    use std::{collections::HashMap, fmt::Debug};

    /// Decode `text` as a `T` and classify the failure.
    fn undecodable<T: DeserializeOwned + Debug>(text: &str) -> UndecodableBody {
        let source = sonic_rs::from_str::<T>(text).expect_err("the fixture must not decode");
        UndecodableBody::of_text::<T>(text.as_bytes(), ContextReading::keyword_spellings(), None, source)
    }

    #[test]
    fn a_failing_top_level_member_is_named() {
        let error = undecodable::<HashMap<String, u16>>(r#"{"id": "not a number"}"#);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "id"),
            "{error:?}"
        );
        assert!(error.to_string().starts_with("the request body member 'id' does not decode: "), "{error}");
    }

    #[test]
    fn a_failing_nested_member_is_named_by_its_path() {
        let error = undecodable::<HashMap<String, HashMap<String, u16>>>(r#"{"endpoint": {"port": "x"}}"#);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "endpoint.port"),
            "{error:?}"
        );
    }

    #[test]
    fn a_document_of_the_wrong_shape_names_no_member() {
        let error = undecodable::<HashMap<String, u16>>("[1, 2]");
        assert!(matches!(error, UndecodableBody::Document { .. }), "{error:?}");
        assert!(error.to_string().starts_with("the request body does not decode: "), "{error}");
    }

    /// The `@context` a body names is no member of the resource, so a failure
    /// elsewhere is named even when the type refuses unknown members.
    #[test]
    fn a_failing_member_is_named_beside_the_context_the_body_carries() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Strict {
            #[serde(rename = "id")]
            _id: u16,
        }

        let text = r#"{"@context": "https://example.org/a", "id": "x"}"#;
        let source = sonic_rs::from_str::<u16>("\"x\"").expect_err("a string is no number");
        let error = UndecodableBody::of_text::<Strict>(text.as_bytes(), ContextReading::keyword_spellings(), None, source);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "id"),
            "{error:?}"
        );
    }

    /// The member is named as the client wrote it, though it was read as the
    /// core term its spelling stands for.
    #[test]
    fn a_failing_member_is_named_as_written() {
        #[derive(Debug, serde::Deserialize)]
        struct Typed {
            #[serde(rename = "id")]
            _id: u16,
        }

        let text = r#"{"@id": "x"}"#;
        let source = sonic_rs::from_str::<u16>("\"x\"").expect_err("a string is no number");
        let error = UndecodableBody::of_text::<Typed>(text.as_bytes(), ContextReading::keyword_spellings(), None, source);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "@id"),
            "{error:?}"
        );
    }

    #[derive(Debug, serde::Deserialize)]
    struct Expiring {
        #[serde(rename = "expiresAt")]
        _expires_at: u16,
    }

    #[derive(Debug, serde::Deserialize)]
    struct Listing {
        #[serde(rename = "items")]
        _items: Vec<Expiring>,
    }

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("JSON")
    }

    /// The value the JSON-LD processor read a member under a term redefining
    /// a core term as is decoded apart from the text, so a failure inside it
    /// is named by the core member, below the members read from the text,
    /// which keep the names the client wrote.
    #[test]
    fn a_failing_value_read_for_a_redefining_term_is_named_by_its_core_member() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("its", "items");
        aliases.redefine("exp", "expiresAt");
        let containers = ContainerTerms::none();
        let held = HeldMember::new(RedefiningTerm::new("exp", "expiresAt"), literal(r#""x""#));
        let holding = MemberHolding::from_iter([(held, HeldReading::Read(literal(r#""tomorrow""#)))]);
        let reading = ContextReading::new(&aliases, &containers).holding(&holding);
        let source = sonic_rs::from_str::<u16>(r#""tomorrow""#).expect_err("a string is no number");
        let error = UndecodableBody::of_text::<Listing>(br#"{"its": [{"exp": "x"}]}"#, reading, None, source);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "its[0].expiresAt"),
            "{error:?}"
        );
    }

    /// The element of a `@set` term is decoded apart from the text too.
    #[test]
    fn a_failing_element_of_a_set_term_is_named_by_its_core_member() {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.alias("exps", "expiresAt");
        let mut containers = ContainerTerms::none();
        containers.contain("exps", TermContainer::Set);
        let source = sonic_rs::from_str::<u16>(r#""tomorrow""#).expect_err("a string is no number");
        let error = UndecodableBody::of_text::<Expiring>(br#"{"exps": ["tomorrow"]}"#, ContextReading::new(&aliases, &containers), None, source);
        assert!(
            matches!(&error, UndecodableBody::Member { member, .. } if member.to_string() == "expiresAt"),
            "{error:?}"
        );
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    enum Mode {
        Inclusive,
        Exclusive,
    }

    #[derive(Debug, serde::Deserialize)]
    struct Registration {
        #[serde(rename = "type")]
        _kind: String,
        #[serde(rename = "mode")]
        _mode: Option<Mode>,
    }

    /// A value none of the tokens a member takes is named with the tokens,
    /// in the words of the request.
    #[test]
    fn a_value_none_of_the_tokens_names_the_value_and_the_tokens() {
        let error = undecodable::<Registration>(r#"{"type": "ContextSourceRegistration", "mode": "bogus"}"#);
        assert!(
            matches!(
                &error,
                UndecodableBody::Member {
                    member,
                    reason: DecodeReason::Declared(DecodeFault::UnknownValue { given, .. }),
                } if member.to_string() == "mode" && *given == WrittenWord::from("bogus".to_owned())
            ),
            "{error:?}"
        );
        pretty_assertions::assert_eq!(
            error.to_string(),
            "the request body member 'mode' does not decode: 'bogus' is not one of inclusive, exclusive"
        );
    }

    #[test]
    fn an_absent_required_member_is_named() {
        let error = undecodable::<Registration>(r#"{"mode": "inclusive"}"#);
        assert!(
            matches!(
                &error,
                UndecodableBody::Document {
                    reason: DecodeReason::Declared(DecodeFault::MissingMember(DeclaredName("type")))
                }
            ),
            "{error:?}"
        );
    }

    /// The line and column the reader counted locate nothing a client reads.
    #[test]
    fn no_refusal_carries_the_place_the_reader_stopped_at() {
        for text in [r#"{"type": "x", "mode": "bogus"}"#, r#"{"mode": "inclusive"}"#, r#"{"type": 5}"#] {
            let error = undecodable::<Registration>(text);
            assert!(!error.to_string().contains(" at line "), "{text}: {error}");
        }
    }

    /// A member holding a JSON literal and one holding raw JSON text.
    #[derive(Debug, serde::Deserialize)]
    struct Spelled {
        /// A literal, admitted from the text it is written as.
        json: JsonLiteral,
        /// Raw JSON text, held as written.
        raw: RawJson,
    }

    /// The retracing decode reads through both path trackers, the reading and
    /// the fault watch; each hands a value read as written on as written, so
    /// a spelling a double rewrites and an integer past 64 bits stay exact.
    #[test]
    fn numbers_read_through_the_retracing_decode_keep_their_spelling() {
        let text = r#"{"json": {"n": [1.50, 123456789012345678901234567890]}, "raw": [1.50, 123456789012345678901234567890]}"#;
        let mut reader = JsonReader::from_str(text);
        let (mut written, mut read) = (Track::new(), Track::new());
        let slot = FaultSlot::default();
        let spelled = Spelled::deserialize(PathTracker::new(
            AliasedDeserializer::new(
                PathTracker::new(Recording::new(&mut reader, &slot), &mut written),
                ContextReading::keyword_spellings().retracing(),
            ),
            &mut read,
        ))
        .expect("the text decodes through the retracing chain");
        pretty_assertions::assert_eq!(spelled.raw.text(), "[1.50, 123456789012345678901234567890]");
        pretty_assertions::assert_eq!(
            spelled.json,
            JsonLiteral::admit(r#"{"n": [1.50, 123456789012345678901234567890]}"#).expect("a literal")
        );
        assert!(spelled.json.text().contains("123456789012345678901234567890"), "{}", spelled.json.text());
    }
}
