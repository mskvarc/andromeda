//! The value object indexes when a tenant of a sealed release upgrades: the
//! upgrade builds, in the live branch and in each Snapshot's, one B-tree by
//! attribute over the instances whose value kind is Object and one over the
//! Property instances holding a JSON literal.

mod built_indexes;
