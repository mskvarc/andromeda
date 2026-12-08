//! The stream buckets when a tenant of a sealed release upgrades: the upgrade
//! fills one bucket per stream and fifteen-minute step of `observedAt` from
//! the geometries the history of the live branch and of each Snapshot's
//! recorded, in the rowstore and the columnstore alike, and indexes them by
//! attribute, box and bucket.

mod filled_buckets;
