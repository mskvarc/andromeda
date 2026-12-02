//! The `is_hoisted` mark when a v1.0.0 tenant upgrades: the upgrade marks the
//! default `location` instances of the live branch and of each Snapshot's, and
//! builds the two instance geometry indexes again over the rows left unmarked.

mod marked_instances;
