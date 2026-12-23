//! Who names an instance a write adds to a Temporal Evolution.

/// Who gave an instance a write adds its `instanceId`.
///
/// An `instanceId` uniquely identifies one instance (clause 4.5.2.2), so a
/// write naming one the history already holds replaces that instance. The
/// spelling of the identifier does not tell who gave it: a client that copies a
/// history, and a Snapshot that captures one, name instances as the broker that
/// minted their identifiers did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstanceNaming {
    /// The write named it, so the history may hold the instance already.
    Supplied,
    /// The broker minted it for this one instance, so no history holds it.
    Minted,
}
