//! The `is_hoisted` mark when a tenant of a sealed release upgrades: the
//! upgrade marks the default `location` instances of the live branch and of
//! each Snapshot's, and builds the two instance geometry indexes again over
//! the rows left unmarked.

mod marked_instances;
