//! What one expiry sweep deleted.

use crate::store::removed_registration::RemovedRegistration;
use andromeda_ngsi_ld_model::csource_change_revision::CsourceChangeRevision;

/// The registrations one expiry sweep deleted, and the revision the sweep
/// drew: every deletion committed together, so they share it.
#[derive(Debug)]
pub struct ExpiredDeletion {
    /// The revision the sweep drew.
    pub revision: CsourceChangeRevision,
    /// Each registration the sweep removed, as it held it, at least one.
    pub registrations: Vec<RemovedRegistration>,
}
