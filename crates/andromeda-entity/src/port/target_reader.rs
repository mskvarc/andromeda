//! What linked Entities are read from the context sources for.

/// What the linked Entities named are read for. The sources asked are the same: every
/// one that takes a query or offers the retrieval of an Entity. What differs is what
/// passing the most Entities one request gathers comes to (clause 4.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetReader {
    /// A `q`. It can't be decided on some of the Entities its hops land on, so a
    /// request that names more than the limit is refused.
    Filter,
    /// A join. An Entity it can't resolve stays the URI its Relationship names (clause
    /// 4.5.23), so no limit refuses the request: what passes one is left out and
    /// reported.
    Join,
}
