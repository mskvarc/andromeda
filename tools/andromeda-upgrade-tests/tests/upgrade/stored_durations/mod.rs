//! The ISO 8601 durations a sealed release stored as text, a registration's
//! `refreshRate` and `management.cacheDuration` and a Snapshot's
//! `snapshotLifetime`, which the upgrade holds as intervals of whole months,
//! days and microseconds.

mod converted_corpus;
mod converted_table;
mod corpus;
mod oracle;
