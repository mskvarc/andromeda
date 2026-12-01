//! How far a geo-query read judges the geometries whose box passes the box
//! test of its relation.
//!
//! The box hits hold every geometry meeting the relation, so a read that
//! leaves the relation to an authority after it (the probe of each Entity a
//! gated page walks, the typed judgement of each Registration a forwarded
//! query selects) reads them alone and spares the exact relation.

/// How far a read judges the geometries whose box passes its box test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judgement {
    /// Not at all: the box hits, which hold every geometry meeting the
    /// relation.
    BoxHits,
    /// By the exact relation, run on the box hits.
    Relation,
}
