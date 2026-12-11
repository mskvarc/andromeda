//! The reading of a member written under a term that redefines a core term,
//! row by row, each checked against the JSON-LD processor: a member read as
//! written expands under the core term as under its own, and one read as
//! another value expands, under the core term, to the values the member
//! expands to under its own (a value object's scalar compared alone, as the
//! reading takes it, the NGSI-LD Null in either spelling as one).

use crate::{
    assembly::null_sentinel::is_null,
    expanded_tree::{ExpandedItem, Scalar, ValueObject},
    held_member_reading::read_held_member,
    held_member_refusal::HeldMemberRefusal,
    processor_decoding::decode_member_values,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{
    context_spec::ContextSpec,
    core_term_values::CoreTermValues,
    engine::processor::JsonLdEngine,
    redefined_member_expansion::RedefinedMemberExpansion,
    user_context_admission::{SubmittedContext, admit_user_context},
};
use andromeda_ngsi_ld_representation::{
    held_member::{HeldMember, HeldReading},
    redefining_term::RedefiningTerm,
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use compact_str::CompactString;
use sonic_rs::{JsonContainerTrait, Value, json};

/// What a row is expected to read as.
#[derive(Debug)]
enum Expected {
    /// The value as written.
    AsWritten,
    /// The value as written, delivered as this value once its map container
    /// is undone.
    Uncontained(Value),
    /// This value in the core member's place.
    Read(Value),
    /// Refused as the core member holding no such values.
    Unheld,
    /// Refused as expanding to a shape no member holds.
    Unshaped,
    /// Refused by the processor.
    Unexpandable,
}

/// The IRI of a core term.
fn core(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/{term}")
}

/// The term `t` defined for the IRI `iri` with the further `members`.
fn term(iri: &str, members: &Value) -> Value {
    let mut definition = json!({"@id": iri});
    members
        .as_object()
        .into_iter()
        .flatten()
        .for_each(|(name, value)| definition[name] = value.clone());
    json!({ "t": definition })
}

/// The expansion of members under `context`, which redefines a core term by
/// `t`, and the term `t` as the context defines it.
async fn held(context: &Value) -> (RedefinedMemberExpansion, RedefiningTerm) {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("JSON"));
    let admitted = admit_user_context(&engine, SubmittedContext::from(spec))
        .await
        .expect("the context is admitted");
    let term = admitted.terms().aliases().redefining_term("t").cloned().expect("t redefines a core term");
    let expansion = admitted.redefined_member_expansion().cloned().expect("the context redefines a core term");
    (expansion, term)
}

/// The values `{key: value}` expands to.
async fn values(expansion: &RedefinedMemberExpansion, key: &str, value: &JsonLiteral) -> Option<Vec<ExpandedItem>> {
    decode_member_values(expansion.expand_member(key, value).await.expect("the member expands")).expect("the member decodes")
}

/// The items as the reading compares them: a value object as its scalar
/// alone, and the NGSI-LD Null in either expanded spelling as one value.
fn scalars(items: Option<Vec<ExpandedItem>>) -> Option<Vec<ExpandedItem>> {
    items.map(|items| {
        items
            .into_iter()
            .map(|item| {
                if is_null(&item) {
                    return ExpandedItem::Value(ValueObject::plain(Scalar::String(CompactString::from(NULL_URI.as_str()))));
                }
                match item {
                    ExpandedItem::Value(value) => ExpandedItem::Value(ValueObject::plain(value.scalar)),
                    other @ (ExpandedItem::Node(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_)) => other,
                }
            })
            .collect()
    })
}

/// Read the member `t: value` under `context` and check it against the
/// processor.
async fn check(context: &Value, value: &Value, expected: &Expected) {
    let (expansion, term) = held(context).await;
    let written = JsonLiteral::admit(&value.to_string()).expect("JSON");
    let member = HeldMember::new(term.clone(), written.clone());
    let row = format!("{context} {value}");
    let under_term = || values(&expansion, term.term().as_str(), &written);
    match (read_held_member(&expansion, &member).await, expected) {
        (Ok(HeldReading::AsWritten), Expected::AsWritten) => {
            pretty_assertions::assert_eq!(values(&expansion, term.core(), &written).await, under_term().await, "{row}");
        }
        (Ok(reading @ HeldReading::AsWritten), Expected::Uncontained(expected)) => {
            let delivered = match reading.delivered(&member).as_slice() {
                [one] => one.to_literal(),
                all => JsonLiteral::admit_value(all),
            }
            .expect("JSON");
            pretty_assertions::assert_eq!(delivered, JsonLiteral::admit(&expected.to_string()).expect("JSON"), "{row}");
            pretty_assertions::assert_eq!(values(&expansion, term.core(), &delivered).await, under_term().await, "{row}");
        }
        (Ok(HeldReading::Read(read)), Expected::Read(expected)) => {
            pretty_assertions::assert_eq!(read, JsonLiteral::admit(&expected.to_string()).expect("JSON"), "{row}");
            pretty_assertions::assert_eq!(scalars(values(&expansion, term.core(), &read).await), scalars(under_term().await), "{row}");
        }
        (Err(HeldMemberRefusal::Unheld { member, expected: _ }), Expected::Unheld)
        | (Err(HeldMemberRefusal::Unshaped { member, .. }), Expected::Unshaped)
        | (Err(HeldMemberRefusal::Unexpandable { member, .. }), Expected::Unexpandable) => {
            pretty_assertions::assert_eq!(member, term, "{row}");
        }
        (outcome, expected) => panic!("{row}: {outcome:?} where {expected:?} was expected"),
    }
}

#[tokio::test]
async fn a_date_time_member_reads_as_the_string_its_term_expands_it_to() {
    let expires_at = core("expiresAt");
    for (members, value, expected) in [
        (
            json!({"@container": "@set"}),
            json!(["2030-01-01T00:00:00Z"]),
            Expected::Read(json!("2030-01-01T00:00:00Z")),
        ),
        (
            json!({"@container": "@set"}),
            json!(["2030-01-01T00:00:00Z", "2031-01-01T00:00:00Z"]),
            Expected::Read(json!(["2030-01-01T00:00:00Z", "2031-01-01T00:00:00Z"])),
        ),
        (json!({}), json!("2030-01-01T00:00:00Z"), Expected::Read(json!("2030-01-01T00:00:00Z"))),
        (
            json!({"@language": "fr"}),
            json!("2030-01-01T00:00:00Z"),
            Expected::Read(json!("2030-01-01T00:00:00Z")),
        ),
        (
            json!({"@container": "@index"}),
            json!({"@none": "2030-01-01T00:00:00Z"}),
            Expected::Read(json!("2030-01-01T00:00:00Z")),
        ),
        (json!({"@container": "@index"}), json!({"k": "2030-01-01T00:00:00Z"}), Expected::Unshaped),
        (json!({"@type": "@id"}), json!("2030-01-01T00:00:00Z"), Expected::Unheld),
        (json!({"@type": "@json"}), json!("2030-01-01T00:00:00Z"), Expected::Unheld),
        (json!({"@container": "@list"}), json!(["2030-01-01T00:00:00Z"]), Expected::Unheld),
    ] {
        check(&term(&expires_at, &members), &value, &expected).await;
    }
}

#[tokio::test]
async fn a_name_or_identifier_member_reads_as_the_absolute_iris_its_term_expands_it_to() {
    for (iri, members, value, expected) in [
        (
            core("watchedAttributes"),
            json!({"@type": "@id"}),
            json!(["https://example.org/speed"]),
            Expected::AsWritten,
        ),
        (core("watchedAttributes"), json!({}), json!(["speed"]), Expected::Unheld),
        (core("watchedAttributes"), json!({"@type": "@id"}), json!(["speed"]), Expected::Unheld),
        (
            core("datasetId"),
            json!({"@type": "@vocab"}),
            json!(["x"]),
            Expected::Read(json!(["https://uri.etsi.org/ngsi-ld/default-context/x"])),
        ),
        (
            core("datasetId"),
            json!({}),
            json!("urn:ngsi-ld:null"),
            Expected::Read(json!("urn:ngsi-ld:null")),
        ),
        (core("datasetId"), json!({}), json!(["urn:ngsi-ld:Dataset:1"]), Expected::Unheld),
    ] {
        check(&term(&iri, &members), &value, &expected).await;
    }
}

#[tokio::test]
async fn a_plain_member_reads_as_the_scalars_its_term_expands_it_to() {
    for (iri, members, value, expected) in [
        (
            core("notification"),
            json!({"@type": "@id"}),
            json!({"format": "keyValues"}),
            Expected::AsWritten,
        ),
        (
            core("notification"),
            json!({"@type": "@json"}),
            json!({"format": "keyValues"}),
            Expected::Unheld,
        ),
        (
            core("notification"),
            json!({"@container": "@index"}),
            json!({"@none": {"format": "keyValues"}}),
            Expected::Uncontained(json!({"format": "keyValues"})),
        ),
        (
            core("notification"),
            json!({"@container": "@id"}),
            json!({"@none": {"format": "keyValues"}}),
            Expected::Uncontained(json!({"format": "keyValues"})),
        ),
        (
            core("notification"),
            json!({"@container": "@index"}),
            json!({"k": {"format": "keyValues"}}),
            Expected::Unshaped,
        ),
        (core("q"), json!({"@type": "@vocab"}), json!("speed>5"), Expected::Unheld),
        (core("q"), json!({"@language": "en"}), json!("speed>5"), Expected::Read(json!("speed>5"))),
        (
            core("throttling"),
            json!({"@container": "@index"}),
            json!({"@none": 5}),
            Expected::Uncontained(json!(5)),
        ),
        (
            core("isActive"),
            json!({"@container": "@index"}),
            json!({"@none": true}),
            Expected::Uncontained(json!(true)),
        ),
        (
            "https://purl.org/geojson/vocab#coordinates".to_owned(),
            json!({}),
            json!([1.5, 2.5]),
            Expected::Unheld,
        ),
    ] {
        check(&term(&iri, &members), &value, &expected).await;
    }
}

/// The JSON-LD 1.1 API Expansion Algorithm refuses a value object under a
/// reverse property (an invalid reverse property value), so the processor
/// refuses the member.
#[tokio::test]
async fn a_member_under_a_reverse_term_is_refused_by_the_processor() {
    check(&json!({"t": {"@reverse": core("subscriptionName")}}), &json!("name"), &Expected::Unexpandable).await;
}

#[test]
fn the_refusal_names_the_core_member_and_the_term() {
    let refusal = HeldMemberRefusal::Unheld {
        member: RedefiningTerm::new("wa", "watchedAttributes"),
        expected: CoreTermValues::References,
    };
    pretty_assertions::assert_eq!(
        refusal.to_string(),
        "the member 'watchedAttributes' written under the term 'wa' expands to other values than the absolute IRIs it holds"
    );
}
