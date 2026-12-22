//! The part of an entity this broker holds and refuses to aggregate on its own.
//!
//! Clause 5.7.4.4 renders the aggregates of the entity merged from every
//! holder's part, up to `lastN` of its instances, so instances of this
//! broker's part that disagree within a period may be past that bound once a
//! Context Source's part joins them.

use crate::error::TemporalError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// An entity whose local part mixes what a requested method cannot combine.
#[derive(Debug)]
pub struct RefusedPart {
    /// The entity the part belongs to.
    pub entity_id: Identifier,
    /// The refusal, which stands unless the part is merged with another one.
    pub error: TemporalError,
}
