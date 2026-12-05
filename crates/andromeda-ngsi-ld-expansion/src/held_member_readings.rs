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
//! A member the processor reads as no value of its core member is kept with
//! its refusal rather than refusing the body: the body is refused for it only
//! when its decoding meets it, as a member inside a value the resource never
//! reads is no member of the resource.

use crate::{held_member_reading::read_held_member, held_member_refusal::HeldMemberRefusal};
use andromeda_jsonld::redefined_member_expansion::RedefinedMemberExpansion;
use andromeda_ngsi_ld_representation::{
    core_term_aliases::CoreTermAliases,
    held_member::{HeldMember, HeldReading, MemberHolding},
    held_member_scan::held_members,
};
use std::collections::HashMap;

/// The readings of the members of one body written under a term redefining a
/// core term, and the refusals of those read as no value of their core member.
#[derive(Debug, Default)]
pub struct HeldMemberReadings {
    /// The reading of every member read as a value of its core member.
    readings: HashMap<HeldMember, HeldReading>,
    /// The refusal of every member read as no value of its core member.
    refusals: HashMap<HeldMember, HeldMemberRefusal>,
}

impl HeldMemberReadings {
    /// Read `found`, the members a body's text holds, through `expansion`,
    /// and in rounds every member the values they are delivered as hold,
    /// found through `aliases`.
    ///
    /// # Errors
    ///
    /// Returns the reader's refusal of a delivered value that is no JSON
    /// value, which no admitted literal is.
    pub async fn read(
        found: Vec<HeldMember>,
        aliases: &CoreTermAliases,
        expansion: &RedefinedMemberExpansion,
    ) -> Result<HeldMemberReadings, serde_json::Error> {
        let mut read = HeldMemberReadings::default();
        let mut round = found;
        while !round.is_empty() {
            let mut inside = Vec::new();
            for member in round {
                if read.readings.contains_key(&member) || read.refusals.contains_key(&member) {
                    continue;
                }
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
    use crate::{held_member_readings::HeldMemberReadings, held_member_refusal::HeldMemberRefusal};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{
        context_spec::ContextSpec,
        engine::processor::JsonLdEngine,
        user_context_admission::{SubmittedContext, admit_user_context},
    };
    use andromeda_ngsi_ld_representation::{
        held_member::{HeldMember, HeldReading},
        held_member_scan::held_members,
    };

    fn literal(text: &str) -> JsonLiteral {
        JsonLiteral::admit(text).expect("JSON")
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

        let (holding, refusals) = HeldMemberReadings::read(found, aliases, expansion)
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
