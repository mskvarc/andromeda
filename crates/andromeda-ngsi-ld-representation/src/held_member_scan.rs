//! Finding, in one pass over a JSON text, every member written under a term
//! redefining a core term.
//!
//! A body decoded straight into a resource has each such member read by the
//! JSON-LD processor before it is decoded ([`held_member`](crate::held_member)),
//! so every member the decoding can meet is found first, at any depth of the
//! text. The value of such a member is not walked: its own members are found
//! in the value it is delivered as once the processor has read it. Nor is a
//! `@context` member, whose keys are term definitions rather than members. A
//! value no JSON literal admits is not taken: the decoding refuses it where it
//! stands.

use crate::{core_term_aliases::CoreTermAliases, held_member::HeldMember};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_number::json_value::json_tokens::{JsonToken, JsonTokens};
use andromeda_ngsi_ld_vocabulary::keyword;

/// Every member of the JSON text `text` written under a term of `aliases`
/// that redefines a core term, in written order, outside the values of such
/// members.
///
/// # Errors
///
/// Returns the reader's refusal of a text that is not one JSON value.
pub fn held_members(text: &[u8], aliases: &CoreTermAliases) -> Result<Vec<HeldMember>, sonic_rs::Error> {
    let mut found = Vec::new();
    let mut tokens = JsonTokens::new(text);
    while let Some(token) = tokens.next_token()? {
        let JsonToken::MemberName(name) = token else {
            continue;
        };
        if name.as_str() == keyword::CONTEXT {
            tokens.written_value()?;
        } else if let Some(term) = aliases.redefining_term(name.as_str()) {
            let written = tokens.written_value()?;
            if let Ok(value) = JsonLiteral::admit_raw(JsonPiece::new(written)) {
                // clone: the member outlives the borrow of the aliases
                found.push(HeldMember::new(term.clone(), value));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use crate::{
        container_terms::TermContainer,
        core_term_aliases::CoreTermAliases,
        held_member::HeldMember,
        held_member_scan::held_members,
        redefining_term::RedefiningTerm,
    };
    use andromeda_json_literal::JsonLiteral;

    fn aliases() -> CoreTermAliases {
        let mut aliases = CoreTermAliases::none();
        aliases.alias("e", "expiresAt");
        aliases.redefine("v", "value");
        aliases.redefine_within("exps", "expiresAt", TermContainer::Set);
        aliases
    }

    fn member(term: RedefiningTerm, value: &str) -> HeldMember {
        HeldMember::new(term, JsonLiteral::admit(value).expect("JSON"))
    }

    #[test]
    fn every_member_under_a_redefining_term_is_found_at_any_depth_in_written_order() {
        let text = br#"{"exps": ["x"], "e": "y", "a": [{"v": 1}, {"b": {"v": {"c": 2}}}, 3, null, true, "s"], "v": 1}"#;
        let v = RedefiningTerm::new("v", "value");
        pretty_assertions::assert_eq!(
            held_members(text, &aliases()).expect("one JSON value"),
            vec![
                member(RedefiningTerm::new("exps", "expiresAt").within(TermContainer::Set), r#"["x"]"#),
                member(v.clone(), "1"),
                member(v.clone(), r#"{"c": 2}"#),
                member(v, "1"),
            ]
        );
    }

    /// A member is read by the processor before anything inside it, so the
    /// members its value holds are found in what it is delivered as.
    #[test]
    fn the_value_of_a_member_under_a_redefining_term_and_a_context_are_not_walked() {
        let text = br#"{"@context": {"v": {"@id": "https://uri.etsi.org/ngsi-ld/hasValue", "@type": "@id"}}, "v": {"v": 1}}"#;
        pretty_assertions::assert_eq!(
            held_members(text, &aliases()).expect("one JSON value"),
            vec![member(RedefiningTerm::new("v", "value"), r#"{"v": 1}"#)]
        );
    }

    /// A number no double holds is held at its exact value.
    #[test]
    fn a_member_holding_a_number_past_a_double_is_found() {
        let text = br#"{"v": 1e400, "a": [{"v": 123456789012345678901234567890}]}"#;
        let v = RedefiningTerm::new("v", "value");
        pretty_assertions::assert_eq!(
            held_members(text, &aliases()).expect("one JSON value"),
            vec![member(v.clone(), "1e400"), member(v, "123456789012345678901234567890")]
        );
    }

    #[test]
    fn a_text_that_is_no_json_value_is_refused() {
        assert!(held_members(b"{\"v\": 1", &aliases()).is_err());
        assert!(held_members(b"1 2", &aliases()).is_err());
    }
}
