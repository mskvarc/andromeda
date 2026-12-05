//! Why a member written under a term that redefines a core term is no value
//! of the core member.

use andromeda_json_literal::admission::JsonLiteralError;
use andromeda_jsonld::{core_term_values::CoreTermValues, error::JsonLdError};
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_representation::redefining_term::RedefiningTerm;
use thiserror::Error;

/// The refusal of a member written under a term that redefines a core term,
/// naming the core member and the term.
#[derive(Debug, Error)]
pub enum HeldMemberRefusal {
    /// The JSON-LD processor refuses the member under the term.
    #[error("the member {member} does not expand: {source}")]
    Unexpandable {
        /// The term the member was written under.
        member: RedefiningTerm,
        /// The processor's refusal.
        #[source]
        source: Box<JsonLdError>,
    },
    /// The member expands to a shape no NGSI-LD document holds.
    #[error("the member {member} expands to a shape no member holds: {source}")]
    Unshaped {
        /// The term the member was written under.
        member: RedefiningTerm,
        /// The refusal of the shape.
        #[source]
        source: Box<EntityRefusal>,
    },
    /// The member expands to values the core member never holds.
    #[error("the member {member} expands to other values than the {expected} it holds")]
    Unheld {
        /// The term the member was written under.
        member: RedefiningTerm,
        /// What the core term's own definition expands a value to.
        expected: CoreTermValues,
    },
    /// The value the member was read as admits no JSON literal.
    #[error("the member {member} is read as a value no JSON literal holds: {source}")]
    Unwritable {
        /// The term the member was written under.
        member: RedefiningTerm,
        /// The refusal of the value.
        #[source]
        source: JsonLiteralError,
    },
}
