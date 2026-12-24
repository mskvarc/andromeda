//! A registration as one committed write left it.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};

/// The registration a create or update wrote, read in the same transaction,
/// and the revision the write drew.
///
/// A change is evaluated against this state rather than one read later, when
/// a subsequent write may already have replaced it.
#[derive(Clone, Debug)]
pub struct WrittenRegistration {
    /// The revision the write drew.
    pub revision: CsourceChangeRevision,
    /// The registration exactly as the write left it.
    pub registration: ContextSourceRegistration,
    /// The identifier each copy of a local subscription (clause 5.8.1.4) carries
    /// at the context source the registration named before, when the write has it
    /// name another, and every one still owed its deletion from before. One under an
    /// identifier that source assigned is named here for the last time, and the
    /// others stay owed their deletion under the registration. Empty for every other
    /// write.
    pub left_behind: Vec<Identifier>,
}
