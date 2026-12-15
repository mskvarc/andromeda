//! The census of the current Entities: exact clause 5.7 entity type and
//! attribute counts, and the carriers of each attribute per type, kept by the
//! statements that write the entities rather than computed from the payloads
//! when a request arrives.
//!
//! Four ledgers (`entity_type_census`, `entity_type_attribute_census`,
//! `attribute_census`, `entity_type_carrier_census`) each hold signed changes
//! to one count, and a count is the sum of the rows sharing its key. The
//! entity statements add their changes in the same statement as the search
//! rows they write ([`delta`]), discovery reads the sums ([`read`]), a page
//! under a projection reads the carriers through its own statement, and a
//! periodic fold keeps each ledger near one row per key ([`fold`]). Every
//! count equals what the search rows' type and instance arrays add up to,
//! which is the invariant the integration suites check the census against.

/// What an update states about the members the census counts.
pub mod counted_members;
/// The changes a set-write adds beside its `entity_search` write.
pub(crate) mod delta;
/// Replacing each key's rows with their sum.
pub mod fold;
/// Each written shape's attribute instances counted once per name and family.
mod instance_tally;
/// The discovery answers read from the ledger sums.
pub mod read;
