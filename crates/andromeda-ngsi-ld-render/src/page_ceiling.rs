//! The most bytes one page of a collection may render to.
//!
//! ETSI GS CIM 009 v1.9.1 clause 5.5.6 raises `TooManyResults` for a request
//! the broker will not serve and leaves the threshold to the broker. The count
//! of a page is bounded by its `limit`, but a count says nothing of what the
//! elements cost once rendered: a thousand entities of a few attributes and a
//! thousand of a few thousand each differ by orders of magnitude. The ceiling
//! is therefore on the rendered bytes, and a page over it is refused whole
//! instead of answered with a smaller page, since clause 5.5.9.1 makes the page
//! size the client's requested maximum.
//!
//! The ceiling is held while the page is written: the member, or the closing
//! bytes, that would take the body past it is refused unwritten, so a page is
//! never rendered further than the ceiling and one member.

use thiserror::Error;

/// The most bytes one page of a collection may render to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageByteCeiling(usize);

impl PageByteCeiling {
    /// A ceiling of `bytes`.
    #[must_use]
    pub const fn new(bytes: usize) -> PageByteCeiling {
        PageByteCeiling(bytes)
    }

    /// The bytes one page may hold.
    #[must_use]
    pub const fn bytes(self) -> usize {
        self.0
    }
}

/// How far a collection's body may grow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageBound {
    /// A page of a paged collection, held to the ceiling.
    Ceiling(PageByteCeiling),
    /// A collection the API does not page (the type and attribute information
    /// of clauses 6.25 to 6.28), which no ceiling holds.
    Unpaged,
}

impl PageBound {
    /// The most bytes the body may hold.
    pub(crate) const fn limit(self) -> usize {
        match self {
            PageBound::Ceiling(ceiling) => ceiling.bytes(),
            PageBound::Unpaged => usize::MAX,
        }
    }
}

/// A page whose body passed the ceiling while it was written.
///
/// `reached` counts the bytes accepted and the refused part of the page (the
/// next member with its separator, or the closing bytes), so it is always
/// above `ceiling`; `written` counts the members written whole before it.
/// When the refused part is the one closing the page, every member was written
/// and the closing bytes alone passed the ceiling, so a smaller `limit` is
/// needed even though `written` equals `members`.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error(
    "the next part of the page would take it to {reached} bytes with {written} of its {members} members written, more than the {ceiling} bytes one page may hold; ask for a smaller limit and follow the next page pointer"
)]
pub struct PageTooLarge {
    /// The bytes the body would have held with the refused part.
    pub(crate) reached: usize,
    /// The members written whole before the refused part.
    pub(crate) written: usize,
    /// The members the page holds.
    pub(crate) members: usize,
    /// The bytes one page may hold.
    pub(crate) ceiling: usize,
}

#[cfg(test)]
mod tests {
    use crate::page_ceiling::PageTooLarge;

    #[test]
    fn the_refusal_names_the_size_reached_the_members_written_and_the_ceiling() {
        let refusal = PageTooLarge {
            reached: 101,
            written: 2,
            members: 5,
            ceiling: 100,
        };
        pretty_assertions::assert_eq!(
            refusal.to_string(),
            "the next part of the page would take it to 101 bytes with 2 of its 5 members written, more than the 100 bytes one page may hold; ask for a smaller limit and follow the next page pointer"
        );
    }
}
