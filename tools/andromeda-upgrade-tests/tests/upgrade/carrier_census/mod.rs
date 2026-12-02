//! The carrier census when a v1.0.0 tenant upgrades: the upgrade counts the
//! Entities of each type carrying each attribute name from the search rows of
//! the live branch and of each Snapshot's, and indexes the ledger by type and
//! name.

mod counted_carriers;
