//! The purges of one client request at its context sources (clauses 4.3.6.1 and 5.6.21.4).
//!
//! The clause selects the entities first and deletes after that. A source selects again for
//! each purge it gets, so one that deletes an attribute the client's filters read can hide its
//! entities from the purges after it. Whatever the filters read of an entity therefore goes
//! after everything else that goes of it at a source, and by one request, unless several hide
//! nothing that is left. A failure leaves the entity so that the filters find it, and a repeat
//! of the client's request deletes what is left.

/// Which purges of one source can be sent as they are.
pub(crate) mod contention;
/// What the purges of one registration carry beside what they name.
pub(crate) mod manner;
/// What keeps a purge from being sent under a registration that offers it.
pub mod obstacle;
/// Which purges are sent for one client request, and which are refused before that.
pub(crate) mod plan;
/// Asking a source which entities a purge deletes there.
pub mod query;
/// The entities the failure of a forwarded purge is reported against.
pub mod report;
/// The purges of the same entities as requests that don't hide these from each other.
mod settlement;
/// One purge a source is to be sent, for one registration or for several of it.
pub(crate) mod source_purge;
/// The purges of a source that told which entities each of them names.
mod told;
/// The order the purges of one client request are sent in.
pub(crate) mod turns;
