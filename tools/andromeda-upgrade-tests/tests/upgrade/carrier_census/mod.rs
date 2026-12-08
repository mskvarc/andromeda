//! The carrier census when a tenant of a sealed release upgrades: the upgrade
//! counts the Entities of each type carrying each attribute name from the
//! search rows of the live branch and of each Snapshot's, and indexes the
//! ledger by type and name.

mod counted_carriers;
