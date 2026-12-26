//! How far through a selection's matches the rows a store read for a page
//! reach, when an in-memory index named a prefix of the page's candidates.

use crate::page_window::PageWindow;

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

impl ReadThrough {
    /// Whether a page of `read` heads read through `window` may miss matches:
    /// it holds fewer heads than the window's limit and stops at the last
    /// candidate of a prefix, past which matches may remain unread.
    #[must_use]
    pub const fn leaves_short(self, read: u32, window: &PageWindow) -> bool {
        match self {
            ReadThrough::EveryMatch => false,
            ReadThrough::LastCandidate => read < window.limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{geo::read_through::ReadThrough, page_window::PageWindow};
    use pretty_assertions::assert_eq;

    /// Clause 5.5.9: only a page stopped at the last candidate of a prefix
    /// may go on past what it read, and only while its window is not full.
    #[test]
    fn only_a_page_short_of_its_window_at_the_end_of_a_prefix_may_miss_matches() {
        let window = PageWindow::offset(100, 0).with_lookahead();
        for (read, short) in [(0, true), (100, true), (101, false)] {
            assert_eq!(ReadThrough::LastCandidate.leaves_short(read, &window), short, "{read} heads");
            assert_eq!(ReadThrough::EveryMatch.leaves_short(read, &window), false, "{read} heads");
        }
    }
}
