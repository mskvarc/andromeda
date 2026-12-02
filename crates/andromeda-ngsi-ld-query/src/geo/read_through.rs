//! How far through a selection's matches the rows a store read for a page
//! reach, when an in-memory index named a prefix of the page's candidates.

/// How far the rows a store read for a page reach through the matches past
/// where the page starts.
///
/// A store cuts a page from a prefix of an index's candidates when the index
/// named only the first of them
/// ([`CandidateExtent::Prefix`](crate::geo::default_location_narrowing::CandidateExtent::Prefix)).
/// Its rows then hold every match up to and including the prefix's last
/// candidate and none past it, so a page that comes back short of its window
/// may continue there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadThrough {
    /// Every match from where the page starts: a page short of its window
    /// holds every match there is.
    EveryMatch,
    /// The matches up to and including the last candidate of the prefix the
    /// page was cut from.
    LastCandidate,
}
