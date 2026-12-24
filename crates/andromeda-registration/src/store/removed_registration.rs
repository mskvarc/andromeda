//! What deleting a registration removed, as the deletion held it.
//!
//! A reduced copy of a local subscription placed at a registration's context
//! source (clause 5.8.1.4) is recorded against that registration. The deletion
//! removes those records in its own transaction, once it holds the
//! registration, so every copy recorded before it is among them and none is
//! recorded after it. What it removed is what the removal tears down at the
//! context source, and the registration it removed names that source.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};

/// One registration a deletion or an expiry sweep removed, with the records of
/// the copies held at its context source that went with it.
#[derive(Debug, Clone)]
pub struct RemovedRegistration {
    /// The registration as the deletion held it when it removed it, after
    /// every write of it committed before. It names the context source the
    /// copies are deleted at.
    pub registration: ContextSourceRegistration,
    /// The identifier each copy the source may hold carries there: every copy
    /// recorded under the registration, its record removed with it, every one
    /// on its way there to take the place of another, and every one withdrawn
    /// before. Each is owed its deletion, so its identifier is forgotten even
    /// when nobody acts on this. One under an identifier the source assigned is
    /// not, and is named here for the last time.
    pub forwarded: Vec<Identifier>,
}

/// A deletion of one registration that removed it, and the revision it drew.
#[derive(Debug)]
pub struct DeletedRegistration {
    /// The revision the deletion drew.
    pub revision: CsourceChangeRevision,
    /// What the deletion removed.
    pub removed: RemovedRegistration,
}
