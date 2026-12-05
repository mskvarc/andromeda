//! Reading every member of a body written under a term redefining a core
//! term, before the body is decoded.
//!
//! The members the body's text holds are found in one pass over it, and the
//! JSON-LD processor reads each distinct one, a term and the canonical text of
//! a value, once ([`read_held_member`]). A
//! member standing inside the value of another is found only once that value
//! is read, in the value it is delivered as, so the reading goes in rounds:
//! each round walks the values the members of the round before are delivered
//! as, which lie strictly inside them. The rounds are therefore bounded by how
//! deep such members nest, never by how many there are, and the body is
//! decoded once, after the last round.
//!
//! A value read in one round is read again in the next for every member
//! inside it, so the values read are bounded by the body rather than by how
//! deep the members nest: together they hold at most [`READ_BODY_LENGTHS`]
//! times the body's length, each expanded under its term and under the core
//! term. A member past the bound is not read.
//!
//! A member the processor reads as no value of its core member, or one past
//! the bound, is kept with its refusal rather than refusing the body: the body
//! is refused for it only when its decoding meets it, as a member inside a
//! value the resource never reads is no member of the resource.

use crate::{held_member_reading::read_held_member, held_member_refusal::HeldMemberRefusal};
use andromeda_jsonld::redefined_member_expansion::RedefinedMemberExpansion;
use andromeda_ngsi_ld_representation::{
    core_term_aliases::CoreTermAliases,
    held_member::{HeldMember, HeldReading, MemberHolding},
    held_member_scan::held_members,
};
use std::collections::HashMap;

/// How many times the length of a body the values of its members under terms
/// redefining core terms may hold together, a value counted once for every
/// such member it stands in.
pub const READ_BODY_LENGTHS: usize = 4;

/// The readings of the members of one body written under a term redefining a
/// core term, and the refusals of those read as no value of their core member.
#[derive(Debug, Default)]
pub struct HeldMemberReadings {
    /// The reading of every member read as a value of its core member.
    readings: HashMap<HeldMember, HeldReading>,
    /// The refusal of every member read as no value of its core member, or
    /// not read for the bound.
    refusals: HashMap<HeldMember, HeldMemberRefusal>,
    /// The bytes of the values handed to the processor so far, each counted
    /// once though expanded under its term and under the core term.
    read_bytes: usize,
}

impl HeldMemberReadings {
    /// Read `found`, the members the text of a body of `body_bytes` holds,
    /// through `expansion`, and in rounds every member the values they are
    /// delivered as hold, found through `aliases`, as long as the values read
    /// stay within [`READ_BODY_LENGTHS`] times the body's length.
    ///
    /// # Errors
    ///
    /// Returns the reader's refusal of a delivered value that is no JSON
    /// value, which no admitted literal is.
    pub async fn read(
        found: Vec<HeldMember>,
        body_bytes: usize,
        aliases: &CoreTermAliases,
        expansion: &RedefinedMemberExpansion,
    ) -> Result<HeldMemberReadings, serde_json::Error> {
        let limit = body_bytes.saturating_mul(READ_BODY_LENGTHS);
        let mut read = HeldMemberReadings::default();
        let mut round = found;
        while !round.is_empty() {
            let mut inside = Vec::new();
            for member in round {
                if read.readings.contains_key(&member) || read.refusals.contains_key(&member) {
                    continue;
                }
                let read_bytes = read.read_bytes.saturating_add(member.value().text().len());
                if read_bytes > limit {
                    let refusal = HeldMemberRefusal::OverRead {
                        member: member.term().clone(), // clone: the refusal names the term of the member it is kept for
                        limit,
                    };
                    read.refusals.insert(member, refusal);
                    continue;
                }
                read.read_bytes = read_bytes;
                match read_held_member(expansion, &member).await {
                    Ok(reading) => {
                        for delivered in reading.delivered(&member) {
                            inside.extend(held_members(delivered.text().as_bytes(), aliases)?);
                        }
                        read.readings.insert(member, reading);
                    }
                    Err(refusal) => {
                        read.refusals.insert(member, refusal);
                    }
                }
            }
            round = inside;
        }
        Ok(read)
    }

    /// The holding a decoding of the body reads the members through, and the
    /// refusal of each member it has no reading of.
    #[must_use]
    pub fn into_parts(self) -> (MemberHolding, HashMap<HeldMember, HeldMemberRefusal>) {
        (self.readings.into_iter().collect(), self.refusals)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        held_member_readings::{HeldMemberReadings, READ_BODY_LENGTHS},
        held_member_refusal::HeldMemberRefusal,
    };
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{
        context_spec::ContextSpec,
        engine::processor::JsonLdEngine,
        user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context},
    };
    use andromeda_ngsi_ld_representation::{
        held_member::{HeldMember, HeldReading},
        held_member_scan::held_members,
        redefining_term::RedefiningTerm,
    };
    use std::time::{Duration, Instant};

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("JSON")
    }

    /// `notification` under `notif`, typed `@id`.
    const NOTIF: &str = r#"{"notif": {"@id": "https://uri.etsi.org/ngsi-ld/notification", "@type": "@id"}}"#;

    /// `value` under `v`, typed with a datatype.
    const V: &str = r#"{"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "https://example.org/T"}}"#;

    /// The user `@context` `context`, admitted by an engine that loads
    /// nothing remote.
    async fn admitted(context: &str) -> AdmittedContext {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        admit_user_context(&engine, SubmittedContext::from(ContextSpec::from_body(literal(context))))
            .await
            .expect("the context is admitted")
    }

    /// The members of `text` read under `context`, and the term `term` it
    /// defines.
    async fn read_under(context: &AdmittedContext, text: &str, term: &str) -> (HeldMemberReadings, RedefiningTerm) {
        let aliases = context.terms().aliases();
        let expansion = context.redefined_member_expansion().expect("the context redefines core terms");
        let found = held_members(text.as_bytes(), aliases).expect("one JSON value");
        let read = HeldMemberReadings::read(found, text.len(), aliases, expansion)
            .await
            .expect("the values are JSON");
        (read, aliases.redefining_term(term).cloned().expect("a redefining term"))
    }

    /// Every member nested in the one before reads the rest of the body
    /// again, so four of them read about four body lengths, and the fifth,
    /// which would read past the bound, is not read; the members inside it
    /// are never found.
    #[tokio::test]
    async fn members_nested_past_the_body_lengths_read_are_not_read() {
        const LEVELS: usize = 12;
        let pad = (0..2000).map(|index| index.to_string()).collect::<Vec<_>>().join(",");
        let text = format!(
            r#"{{"type":"Subscription",{}"pad":[{pad}]{}}}"#,
            r#""notif":{"#.repeat(LEVELS),
            "}".repeat(LEVELS)
        );
        let (read, notif) = read_under(&admitted(NOTIF).await, &text, "notif").await;
        let limit = READ_BODY_LENGTHS * text.len();
        pretty_assertions::assert_eq!(read.readings.len(), READ_BODY_LENGTHS);
        assert!(read.read_bytes <= limit, "{} bytes read past {limit}", read.read_bytes);
        let refused = read.refusals.values().collect::<Vec<_>>();
        assert!(
            matches!(refused.as_slice(), [HeldMemberRefusal::OverRead { member, limit: refused_at }] if *member == notif && *refused_at == limit),
            "{refused:?}"
        );
    }

    /// Numbers of the same digits with the decimal point elsewhere are
    /// distinct values, each read once and found again by its own text; the
    /// spellings of one value are one member.
    #[tokio::test]
    async fn numbers_of_the_same_digits_are_each_read_once_and_found_by_their_text() {
        const EXPONENTS: usize = 200;
        let numbers = (1..=EXPONENTS).map(|exponent| format!("1e-{exponent}")).collect::<Vec<_>>();
        let spellings = ["1", "0.1", "1e-1", "10e-2", "0.0001", "1"];
        let entries = numbers
            .iter()
            .map(String::as_str)
            .chain(spellings)
            .map(|number| format!(r#"{{"key":"k","v":{number}}}"#))
            .collect::<Vec<_>>();
        let text = format!(r#"{{"type":"Snapshot","receiverInfo":[{}]}}"#, entries.join(","));
        let (read, v) = read_under(&admitted(V).await, &text, "v").await;
        pretty_assertions::assert_eq!((read.readings.len(), read.refusals.len()), (EXPONENTS + 1, 0));
        let (holding, _) = read.into_parts();
        for number in numbers.iter().map(String::as_str).chain(spellings) {
            let value = literal(number);
            pretty_assertions::assert_eq!(
                holding.reading_of(&v, value.piece()).expect("JSON"),
                Some(&HeldReading::Read(literal(number))),
                "{number}"
            );
        }
    }

    /// A value of many members is read once, its members holding no member
    /// under a redefining term. Expanding a value of 200,000 members under
    /// its term and under the core term, and comparing its reading with it,
    /// costs a few seconds, where merging each expanded member into those
    /// before it and searching the value for every member of its reading
    /// cost minutes: the bound sits about an order of magnitude from each.
    #[tokio::test]
    async fn an_object_of_many_members_is_read_once() {
        const MEMBERS: usize = 200_000;
        const BOUND: Duration = Duration::from_secs(20);
        let context = admitted(NOTIF).await;
        let members = (0..MEMBERS).map(|index| format!(r#""a{index}":{index}"#)).collect::<Vec<_>>();
        let value = format!("{{{}}}", members.join(","));
        let text = format!(r#"{{"type":"Subscription","notif":{value}}}"#);
        let started = Instant::now();
        let (read, notif) = read_under(&context, &text, "notif").await;
        let elapsed = started.elapsed();
        assert!(elapsed < BOUND, "reading a value of {MEMBERS} members took {elapsed:?}");
        pretty_assertions::assert_eq!((read.readings.len(), read.refusals.len(), read.read_bytes), (1, 0, value.len()));
        pretty_assertions::assert_eq!(read.readings.get(&HeldMember::new(notif, literal(&value))), Some(&HeldReading::AsWritten));
    }

    /// `notif` stands for `notification` typed `@id`, which changes nothing
    /// for an object, so its value is read as written and the members inside
    /// it in the round after: `v`, typed with a datatype, as the plain string,
    /// and `named`, which drops the `@vocab` of `attributes`, kept with its
    /// refusal.
    #[tokio::test]
    async fn members_inside_a_value_read_as_written_are_read_in_the_round_after_it() {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
        let context = r#"{
            "notif": {"@id": "https://uri.etsi.org/ngsi-ld/notification", "@type": "@id"},
            "named": "https://uri.etsi.org/ngsi-ld/attributes",
            "v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "https://example.org/T"}
        }"#;
        let admitted = admit_user_context(&engine, SubmittedContext::from(ContextSpec::from_body(literal(context))))
            .await
            .expect("the context is admitted");
        let aliases = admitted.terms().aliases();
        let expansion = admitted.redefined_member_expansion().expect("the context redefines core terms");
        let term = |name: &str| aliases.redefining_term(name).cloned().expect("a redefining term");
        let text = br#"{"notif": {"named": ["speed"], "receiverInfo": [{"key": "k", "v": "1"}]}}"#;
        let found = held_members(text, aliases).expect("one JSON value");
        let notification = HeldMember::new(term("notif"), literal(r#"{"named": ["speed"], "receiverInfo": [{"key": "k", "v": "1"}]}"#));
        pretty_assertions::assert_eq!(found, vec![notification]);

        let (holding, refusals) = HeldMemberReadings::read(found, text.len(), aliases, expansion)
            .await
            .expect("the values are JSON")
            .into_parts();
        let notified = literal(r#"{"named": ["speed"], "receiverInfo": [{"key": "k", "v": "1"}]}"#);
        pretty_assertions::assert_eq!(
            holding.reading_of(&term("notif"), notified.piece()).expect("JSON"),
            Some(&HeldReading::AsWritten)
        );
        pretty_assertions::assert_eq!(
            holding.reading_of(&term("v"), literal(r#""1""#).piece()).expect("JSON"),
            Some(&HeldReading::Read(literal(r#""1""#)))
        );
        let named = term("named");
        assert!(
            matches!(
                refusals.get(&HeldMember::new(named.clone(), literal(r#"["speed"]"#))),
                Some(HeldMemberRefusal::Unheld { member, .. }) if *member == named
            ),
            "{refusals:?}"
        );
    }
}
