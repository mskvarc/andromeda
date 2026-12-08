//! The typed value indexes when a tenant of a sealed release upgrades: the
//! upgrade builds the five typed B-trees of the live branch and of each
//! Snapshot's again under their own names, keys and predicates, each holding
//! the Entity key and the instance's expiry, and the string index its value
//! kind too.

mod included_keys;
