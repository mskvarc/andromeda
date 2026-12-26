//! Persistence layer for NGSI-LD entities.

/// A page of a compiled entity query built for its read.
mod built_page;
/// The discovery census the entity statements keep beside the search rows.
pub mod census;
/// Executing a compiled entity query: its page, its total and its identifiers.
pub mod compiled_query;
/// Counting a total its page does not carry, past the guard of JSON literals.
mod count_total;
/// The reads that let a deletion skip the payload it removes.
pub mod deletion_outline;
/// Reading interned keys back as the names the dictionaries hold.
pub(crate) mod dictionary_join;
/// Reading the types one entity carries from its search row.
pub mod entity_types;
/// Removing entities and attribute instances whose `expiresAt` has passed.
pub mod expiry;
/// A settled page's heads and the rows of the heads it keeps in one statement.
pub mod fused_page;
/// How strongly a transaction locks the identity rows it writes.
pub mod identity_row_lock;
/// One Entity a create or update statement wrote, and when it committed.
pub mod landed_entity;
/// Listing the entities a query's Relationships name that context sources may
/// be asked for.
mod linked_targets;
/// One Entity a transaction locked before its writes, and the version its
/// current state stands at.
pub mod locked_entity;
/// Row-to-domain conversions for the `entities` table.
pub mod mapper;
/// Reading one page of a compiled entity query with the rows of its heads.
pub mod page_read;
/// The parallel bind vectors every entity statement is driven from.
pub mod params;
/// Direct implementations of entity policy ports.
mod port;
/// One Entity a statement refused to write because it holds a later instant.
pub mod predated_entity;
/// The statements that read one entity's current state.
pub mod read;
/// One Entity a delete statement removed, and when it committed.
pub mod removed_entity;
/// The PostgreSQL entity store.
pub mod repo;
/// The rows of a page read into memory to be assembled together.
mod row_batch;
/// How a set-write stages one hoisted geometry of one entity row.
pub mod staged_geometry;
/// The Scopes one entity's search row is matched by and read back from.
pub mod staged_scopes;
/// Entities read back from their heads and rows, and assembled.
pub mod stored_entities;
/// What an Entity row or census ledger that no longer reads back looks like.
pub mod stored_entity_error;
/// An Entity's head, read back by the order heads are selected in.
pub mod stored_head;
/// The Entities of a page's heads, read back one at a time in page order.
pub mod streamed_entities;
/// The clause 4.5.1 invariant that every stored entity carries at least one type.
pub mod types_present;
/// An Entity a read over many reached that does not read back.
pub(crate) mod unreadable_entity;
/// The statements that write the three current-state entity relations.
pub mod write;
/// What one update or delete statement wrote and refused.
pub mod written_entities;
/// The Temporal Evolution a create or update writes beside the current state.
pub mod written_evolution;
/// What one batch create or update landed, and the evolutions it wrote.
pub mod written_states;
