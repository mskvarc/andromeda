//! A registration an update holds: read inside the write that replaces it,
//! after every write of it committed before.

use crate::store::registration_write::RegistrationWrite;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;

/// The registration an update merges its Fragment into, and the write that
/// holds it until the replacement commits or the write is dropped.
pub struct HeldRegistration<'store> {
    /// The registration as the write holds it, which clause 5.5.8 calls the
    /// current content of the target.
    pub registration: ContextSourceRegistration,
    /// The write, which no other write of the registration commits beside.
    pub write: Box<dyn RegistrationWrite + 'store>,
}
