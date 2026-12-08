//! The `createdAt` stream index of history when a tenant of a sealed release
//! upgrades: the upgrade builds it again over every row, deletions included,
//! in the live history and in each Snapshot's, so a removal naming streams
//! alone reads a rowstore chunk through it and still removes the batches of a
//! converted chunk whole.

mod created_at_index;
mod delete_by_query;
mod evolution_deletion;
mod stored_history;
mod stream_removal_plan;
mod upgraded_history;
mod windowed_deletion;
