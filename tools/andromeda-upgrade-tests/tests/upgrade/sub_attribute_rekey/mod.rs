//! The sub-attribute equality keys of a JSON literal when a tenant of a sealed
//! release upgrades: the upgrade lists every row whose tree holds a JSON
//! literal, in the live branch and in a Snapshot's, and the pass the broker
//! runs when it opens the tenant writes their keys again as a write computes
//! them and empties each list.

mod listed_rows;
