//! Holding a member of a compact node as written, for the JSON-LD processor.
//!
//! A member written under a term that redefines its core term, and a typed
//! member holding one, mean what JSON-LD 1.1 expansion makes of them under the
//! terms they were written with (clause 5.5.7). The typed read does not judge
//! them: it places them in the node they belong to and holds their value as
//! written, and the request that carries them is expanded by the JSON-LD
//! processor.
//!
//! A document read under a context with no redefining term never holds a
//! member, so the holding is kept out of the readers' member loops (`#[cold]`),
//! which every member of such a document passes through.

use crate::node_refusal::{NodeReadError, NodeRefusal};
use andromeda_json_literal::admission::JsonLiteralError;
use andromeda_ngsi_ld_representation::{compact_node::CompactNode, redefined_members::RedefinedMembers, redefining_term::RedefiningTerm};

/// Hold `member`, written under `term`, in `held`.
///
/// # Errors
///
/// Returns [`NodeRefusal::Redefined`] for a value no JSON literal admits,
/// naming the member by its core name.
#[cold]
pub(crate) fn hold_under<'n, N: CompactNode<'n>>(held: &mut RedefinedMembers, term: &RedefiningTerm, member: N) -> Result<(), NodeReadError> {
    held.hold_under(term, member.literal().map_err(|source| refused(source, term.core()))?);
    Ok(())
}

/// Hold `member`, the value of the core member `core`, which holds a member
/// written under a redefining term inside, in `held`.
///
/// # Errors
///
/// As [`hold_under`].
#[cold]
pub(crate) fn hold_as_core<'n, N: CompactNode<'n>>(held: &mut RedefinedMembers, core: &'static str, member: N) -> Result<(), NodeReadError> {
    held.hold_as_core(core, member.literal().map_err(|source| refused(source, core))?);
    Ok(())
}

/// The refusal of a held value no JSON literal admits, at the core member
/// `core` (a refusal names a member by its core name).
pub(crate) fn refused(source: JsonLiteralError, core: &str) -> NodeReadError {
    NodeReadError::from(NodeRefusal::Redefined { source: Box::new(source) }).within_member(core)
}
