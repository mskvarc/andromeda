//! What deserializing each value that parses from a string reads, and the
//! refusal of each text it refuses: through the JSON reader at the root and
//! as a member of an object, through a deserializer of a borrowed string, and
//! through one of bytes that are no UTF-8.

use crate::{
    attribute_name::AttributeName,
    coerced_term::CoercedTerm,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    ngsi_ld_urn::SubscriptionId,
    reference::NgsiLdReference,
    scope::path::ScopePath,
    tenant::TenantName,
    time::{date::NgsiLdDate, date_time::NgsiLdDateTime, time_of_day::NgsiLdTime},
    uri::Uri,
};
use serde::{
    Deserialize,
    de::{
        DeserializeOwned,
        value::{BorrowedStrDeserializer, BytesDeserializer, Error as ValueError},
    },
};
use std::fmt::Debug;

/// An object holding one member `v`.
#[derive(Debug, Deserialize)]
struct Holder<T> {
    /// The member.
    v: T,
}

/// One reading's outcome, as one line.
fn shown<V: Debug, E: ToString>(read: Result<V, E>) -> String {
    match read {
        Ok(value) => format!("ok {value:?}"),
        Err(refusal) => format!("err {}", refusal.to_string()),
    }
}

/// What each reading of `T` gives for the accepted string `accepted` and the
/// refused string `refused`, one line each.
fn readings<T: DeserializeOwned + Debug>(accepted: &str, refused: &str) -> Vec<String> {
    let json = |text: &str| sonic_rs::to_string(text).expect("a string is written");
    vec![
        shown(sonic_rs::from_str::<T>(&json(accepted))),
        shown(sonic_rs::from_str::<T>(&json(refused))),
        shown(sonic_rs::from_str::<T>("5")),
        shown(sonic_rs::from_str::<Holder<T>>(&format!(r#"{{"v":{}}}"#, json(refused))).map(|holder| holder.v)),
        shown(T::deserialize(BorrowedStrDeserializer::<ValueError>::new(accepted))),
        shown(T::deserialize(BorrowedStrDeserializer::<ValueError>::new(refused))),
        shown(T::deserialize(BytesDeserializer::<ValueError>::new(b"\xff"))),
    ]
}

/// Each reading's outcome, in the order the test reads them: a refusal at
/// the root carries no position, the reader writing the position only of a
/// refusal raised while it reads.
const PINNED: [&str; 84] = [
    "ok NgsiLdDateTime(2024-01-01T00:00:00.500Z)",
    "err NGSI-LD DateTime value has a trailing zone designator other than the literal character 'Z'",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err NGSI-LD DateTime value has a trailing zone designator other than the literal character 'Z' at line 1 column 33\n\n\t0+00:00\"}\n\t........^\n",
    "ok NgsiLdDateTime(2024-01-01T00:00:00.500Z)",
    "err NGSI-LD DateTime value has a trailing zone designator other than the literal character 'Z'",
    "err invalid value: byte array, expected a string",
    "ok NgsiLdDate(2024-02-29)",
    "err NGSI-LD Date value names no calendar day",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err NGSI-LD Date value names no calendar day at line 1 column 18\n\n\t3-02-29\"}\n\t........^\n",
    "ok NgsiLdDate(2024-02-29)",
    "err NGSI-LD Date value names no calendar day",
    "err invalid value: byte array, expected a string",
    "ok NgsiLdTime(12:30:00)",
    "err NGSI-LD Time value names no time of day",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err NGSI-LD Time value names no time of day at line 1 column 17\n\n\t:00:00Z\"}\n\t........^\n",
    "ok NgsiLdTime(12:30:00)",
    "err NGSI-LD Time value names no time of day",
    "err invalid value: byte array, expected a string",
    "ok Identifier(Uri(Urn(Urn(urn:ngsi-ld:Vehicle:1))))",
    "err invalid URI: not a valid URN, URL or IRI",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err invalid URI: not a valid URN, URL or IRI at line 1 column 17\n\n\tt a uri\"}\n\t........^\n",
    "ok Identifier(Uri(Urn(Urn(urn:ngsi-ld:Vehicle:1))))",
    "err invalid URI: not a valid URN, URL or IRI",
    "err invalid value: byte array, expected a string",
    "ok Uri(Url(Url { scheme: \"https\", cannot_be_a_base: false, username: \"\", password: None, host: Some(Domain(\"example.org\")), port: None, path: \"/a\", query: None, fragment: None }))",
    "err invalid URI: not a valid URN, URL or IRI",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err invalid URI: not a valid URN, URL or IRI at line 1 column 29\n\n\ts space\"}\n\t........^\n",
    "ok Uri(Url(Url { scheme: \"https\", cannot_be_a_base: false, username: \"\", password: None, host: Some(Domain(\"example.org\")), port: None, path: \"/a\", query: None, fragment: None }))",
    "err invalid URI: not a valid URN, URL or IRI",
    "err invalid value: byte array, expected a string",
    "ok EntityTypeName(\"Vehicle\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err a name must be a term, a compact IRI or an absolute IRI at line 1 column 16\n\n\tehi cle\"}\n\t........^\n",
    "ok EntityTypeName(\"Vehicle\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid value: byte array, expected a string",
    "ok AttributeName(\"speed\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err a name must be a term, a compact IRI or an absolute IRI at line 1 column 14\n\n\t\"sp eed\"}\n\t........^\n",
    "ok AttributeName(\"speed\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid value: byte array, expected a string",
    "ok NgsiLdReference(\"https://example.org/r\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err a name must be a term, a compact IRI or an absolute IRI at line 1 column 11\n\n\tv\":\"a b\"}\n\t........^\n",
    "ok NgsiLdReference(\"https://example.org/r\")",
    "err a name must be a term, a compact IRI or an absolute IRI",
    "err invalid value: byte array, expected a string",
    "ok TenantName(\"tenant1\")",
    "err tenant name must match [A-Za-z_][A-Za-z0-9_-]*",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err tenant name must match [A-Za-z_][A-Za-z0-9_-]* at line 1 column 15\n\n\t1tenant\"}\n\t........^\n",
    "ok TenantName(\"tenant1\")",
    "err tenant name must match [A-Za-z_][A-Za-z0-9_-]*",
    "err invalid value: byte array, expected a string",
    "ok CoercedTerm(\"https://example.org/term\")",
    "err a context-coerced value must not be empty",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err a context-coerced value must not be empty at line 1 column 8\n\n\t{\"v\":\"\"}\n\t.......^\n",
    "ok CoercedTerm(\"https://example.org/term\")",
    "err a context-coerced value must not be empty",
    "err invalid value: byte array, expected a string",
    "ok ScopePath(\"/Madrid/Gran_Via\")",
    "err value does not satisfy the NGSI-LD scope grammar",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err value does not satisfy the NGSI-LD scope grammar at line 1 column 17\n\n\tdrid//x\"}\n\t........^\n",
    "ok ScopePath(\"/Madrid/Gran_Via\")",
    "err value does not satisfy the NGSI-LD scope grammar",
    "err invalid value: byte array, expected a string",
    "ok SubscriptionId(Urn(urn:ngsi-ld:Subscription:1))",
    "err identifier must use the 'urn:ngsi-ld:Subscription:' prefix",
    "err invalid type: integer `5`, expected a string at line 1 column 1\n\n\t5\n\t^\n",
    "err identifier must use the 'urn:ngsi-ld:Subscription:' prefix at line 1 column 30\n\n\tpshot:1\"}\n\t........^\n",
    "ok SubscriptionId(Urn(urn:ngsi-ld:Subscription:1))",
    "err identifier must use the 'urn:ngsi-ld:Subscription:' prefix",
    "err invalid value: byte array, expected a string",
];

#[test]
fn every_value_read_from_a_string_reads_and_refuses_as_pinned() {
    let read = [
        readings::<NgsiLdDateTime>("2024-01-01T00:00:00.5Z", "2024-01-01T00:00:00+00:00"),
        readings::<NgsiLdDate>("2024-02-29", "2023-02-29"),
        readings::<NgsiLdTime>("12:30:00Z", "25:00:00Z"),
        readings::<Identifier>("urn:ngsi-ld:Vehicle:1", "not a uri"),
        readings::<Uri>("https://example.org/a", "urn:ngsi-ld:has space"),
        readings::<EntityTypeName>("Vehicle", "Vehi cle"),
        readings::<AttributeName>("speed", "sp eed"),
        readings::<NgsiLdReference>("https://example.org/r", "a b"),
        readings::<TenantName>("tenant1", "1tenant"),
        readings::<CoercedTerm>("https://example.org/term", ""),
        readings::<ScopePath>("/Madrid/Gran_Via", "Madrid//x"),
        readings::<SubscriptionId>("urn:ngsi-ld:Subscription:1", "urn:ngsi-ld:Snapshot:1"),
    ]
    .concat();
    pretty_assertions::assert_eq!(read, PINNED);
}
