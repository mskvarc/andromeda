//! Registration persistence ports, one per capability their callers use, and
//! the commands they take.
//!
//! A registration is created or replaced through a
//! [`RegistrationWrite`](crate::store::registration_write::RegistrationWrite)
//! that [`RegistrationRecords::begin_write`](crate::store::registration_records::RegistrationRecords::begin_write) or
//! [`RegistrationRecords::begin_update`](crate::store::registration_records::RegistrationRecords::begin_update)
//! begins before the conflict check the write must pass, so the check reads
//! the local Entities and the claims of other proxied registrations inside
//! the write it admits.
//!
//! `update` takes a fully resolved value set rather than a fragment: clause
//! 5.5.8 defines a registration update as a merge against the current content
//! of the registration, and that merge is policy. The write that replaces the
//! registration holds it from before it is read, so the merge is made against
//! what the replacement overwrites, and the store applies a decided row.
//!
//! # Information a backend can preselect against
//!
//! Registration `information` (clause 5.2.9) is a nested structure: each item
//! carries entity selectors, property names and relationship names. Held as a
//! single document it cannot be preselected against, so implementations store
//! it in a form the matching reads answer from directly, and every method that
//! creates, replaces or removes a registration writes, replaces or removes
//! that form with the rest of the registration. This is part of the port
//! contract, not an implementation detail.
//!
//! Two invariants define the contract.
//!
//! Atomicity: a registration's `information` is written, replaced or removed
//! in the same transaction as the rest of the registration. No intermediate
//! state in which the two disagree may ever be observable by a concurrent
//! reader, and a failed mutation leaves both untouched.
//!
//! Superset preselection:
//! [`RegistrationRouting::find_matching`](crate::store::registration_routing::RegistrationRouting::find_matching) and
//! [`RegistrationWrite::find_overlapping`](crate::store::registration_write::RegistrationWrite::find_overlapping)
//! narrow candidates. The typed residual evaluation over the returned
//! registrations remains the oracle deciding final membership, so a preselect
//! may return registrations that do not ultimately match (that costs residual
//! CPU) but must never omit one that does. A false negative silently drops a
//! context source from distributed operations.
//!
//! # Where the stored form is derived
//!
//! The port supplies no separate selector-summary type, and deliberately so.
//! JSON-LD expansion of `information` happens in the service layer before any
//! store call, so entity types, property names and relationship names reach
//! this port already expanded to IRIs inside the typed
//! [`RegistrationInfo`](andromeda_ngsi_ld_model::registration::info::RegistrationInfo)
//! values carried by [`CreateCsrParams`](crate::store::create_params::CreateCsrParams) and
//! [`ResolvedCsrUpdate`](crate::resolved_update::ResolvedCsrUpdate). Those
//! values are the complete and authoritative input; deriving a second
//! domain-side summary type would duplicate them and would force the domain to
//! know how a particular backend interns names or encodes operations.
//! Implementations therefore derive their stored form store-side from the
//! typed `information` they are handed, and own its encoding.

pub mod create_params;
pub mod entity_presence;
pub mod expired_deletion;
pub mod expired_registrations;
pub mod forwarding_outcome;
pub mod held_registration;
pub mod mutation;
pub mod page;
pub mod preselect;
pub mod registration_claim;
pub mod registration_directory;
pub mod registration_records;
pub mod registration_routing;
pub mod registration_write;
pub mod removed_registration;
pub mod update_fragment;
pub mod written_registration;
