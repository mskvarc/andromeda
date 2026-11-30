//! What an in-memory spatial index established about a geo-query's default
//! `location` instances before the store runs it.

use crate::{cursor::PageCursor, page_window::PageStart, read_order::ReadOrder};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// Which entities' default `location` instance can satisfy a geo-query, when an
/// index has already answered that part of it.
///
/// Clause 5.7.2.4 counts an entity as matching when any instance of the target
/// `GeoProperty` meets the restriction. An index that holds one geometry per
/// entity (the default instance, the one carrying no `datasetId` or, when
/// every instance carries one, the first, clause 4.5.16.1) can answer for
/// that instance only. Its answer therefore narrows the default-instance half
/// of the relation and nothing else: every other instance of `location` is
/// still evaluated by the store, so an entity whose only matching instance has
/// a `datasetId` is found whatever the index held.
///
/// Meaningful only on a geo-query whose `geoproperty` is `location`; any other
/// `GeoProperty` is never narrowed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DefaultLocationNarrowing {
    /// No index answered: the store evaluates every instance itself.
    #[default]
    Unnarrowed,
    /// The index answered: the entities whose default instance can satisfy
    /// the geo-query, from where the page starts, in the order it is read.
    /// The store still re-verifies each of them, so an entity named here that
    /// no longer matches is dropped. Candidates read past a page's cursor
    /// name none before it, so only that page reads them.
    Candidates(OrderedCandidates),
}

/// Whether an index named every candidate within the identifiers its read
/// covered, or the first of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateExtent {
    /// Every candidate within the read's identifiers: an entity among them
    /// named nowhere has no default instance meeting the geo-query, and an
    /// empty list means none of them has. A read from the first or the last
    /// identifier covers every identifier, and one past a page's cursor only
    /// those past it in the order it runs.
    Complete,
    /// The first candidates in the read's order, every one up to and
    /// including the last named; past it the index holds more.
    Prefix,
}

/// Which identifiers an index's read of candidates covered, by where it
/// started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateRange {
    /// Every identifier: the read started at the first identifier or the
    /// last.
    Whole,
    /// The identifiers past a page's cursor in the order the page is read:
    /// the read started there, so it names no candidate before the cursor.
    PastCursor,
}

impl CandidateRange {
    /// The identifiers a read starting where a page starting at `start`
    /// starts covers.
    const fn of(start: &PageStart) -> CandidateRange {
        match start {
            PageStart::Offset(_) | PageStart::Cursor(None | Some(PageCursor::End)) => CandidateRange::Whole,
            PageStart::Cursor(Some(PageCursor::After(_) | PageCursor::Before(_))) => CandidateRange::PastCursor,
        }
    }
}

/// The entities an index names as the candidates whose default `location`
/// instance can satisfy a geo-query, past where a page starts and in the
/// order the page is read in, each once.
///
/// A page that reads candidates in identifier order walks them until it is
/// full, whatever their number. A reader that looks each one up beside its own
/// spatial index reads them only when they are [`CandidateExtent::Complete`],
/// were read over every identifier rather than past a cursor, and number at
/// most [`OrderedCandidates::LOOKED_UP`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedCandidates {
    /// The candidates in `order`, each once.
    ids: Vec<Identifier>,
    /// The order the candidates run in: ascending by identifier from the
    /// page's start, or descending towards it.
    order: ReadOrder,
    /// The identifiers the read covered.
    range: CandidateRange,
    /// Whether the candidates are every one within `range` or a prefix.
    extent: CandidateExtent,
}

impl OrderedCandidates {
    /// The most candidates a reader that looks each one up by its identifier
    /// takes. A store's own spatial index reads the instances a box holds
    /// from a few adjacent pages, so past a few dozen candidates the box reads
    /// less.
    pub const LOOKED_UP: usize = 64;

    /// `ids`, read from where a page starting at `start` starts in the order
    /// it is read, each once, and every candidate or a prefix of them as
    /// `extent` says.
    #[must_use]
    pub const fn new(ids: Vec<Identifier>, start: &PageStart, extent: CandidateExtent) -> OrderedCandidates {
        OrderedCandidates {
            ids,
            order: start.read_order(),
            range: CandidateRange::of(start),
            extent,
        }
    }

    /// The candidates, in [`OrderedCandidates::order`].
    #[must_use]
    pub fn ids(&self) -> &[Identifier] {
        &self.ids
    }

    /// The order the candidates run in.
    #[must_use]
    pub const fn order(&self) -> ReadOrder {
        self.order
    }

    /// Whether the candidates are every one or a prefix.
    #[must_use]
    pub const fn extent(&self) -> CandidateExtent {
        self.extent
    }

    /// The last candidate named, which a prefix reaches up to; `None` when
    /// none is.
    #[must_use]
    pub fn last(&self) -> Option<&Identifier> {
        self.ids.last()
    }

    /// Every candidate, for a reader that looks each one up in place of its
    /// spatial index: `None` when they are a prefix, were read past a page's
    /// cursor, or number more than [`OrderedCandidates::LOOKED_UP`].
    ///
    /// Such a reader answers for every identifier, a total counting every
    /// match among them, so it takes only candidates that are every one there
    /// is. Candidates read past a cursor name none before it.
    #[must_use]
    pub fn looked_up(&self) -> Option<&[Identifier]> {
        match (self.range, self.extent) {
            (CandidateRange::Whole, CandidateExtent::Complete) if self.ids.len() <= OrderedCandidates::LOOKED_UP => Some(&self.ids),
            (CandidateRange::Whole | CandidateRange::PastCursor, CandidateExtent::Complete | CandidateExtent::Prefix) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cursor::PageCursor,
        geo::default_location_narrowing::{CandidateExtent, OrderedCandidates},
        page_window::PageStart,
        read_order::ReadOrder,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use pretty_assertions::assert_eq;

    fn vehicle(n: usize) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:v{n:03}").parse().expect("a well-formed URI")
    }

    fn vehicles(count: usize) -> Vec<Identifier> {
        (0..count).map(vehicle).collect()
    }

    #[test]
    fn a_reader_looking_each_candidate_up_takes_at_most_sixty_four_complete_ones() {
        let complete = |count| OrderedCandidates::new(vehicles(count), &PageStart::Offset(0), CandidateExtent::Complete);
        assert_eq!(complete(64).looked_up().map(<[Identifier]>::to_vec), Some(vehicles(64)));
        assert_eq!(complete(65).looked_up(), None);
        assert_eq!(complete(0).looked_up().map(<[Identifier]>::is_empty), Some(true));
    }

    #[test]
    fn a_prefix_is_looked_up_by_no_reader_however_short() {
        let before = PageStart::Cursor(Some(PageCursor::Before(vehicle(9))));
        let prefix = OrderedCandidates::new(vehicles(3), &before, CandidateExtent::Prefix);
        assert_eq!(prefix.looked_up(), None);
        assert_eq!(prefix.last(), vehicles(3).last());
        assert_eq!(prefix.order(), ReadOrder::Descending);
    }

    /// Ten matches, a page of three continued past the third: the candidates
    /// past it are the other seven, every one there, and a total counting
    /// them alone would report 7 where clause 6.3.13 asks for 10.
    #[test]
    fn complete_candidates_read_past_a_cursor_are_looked_up_by_no_reader() {
        let after = PageStart::Cursor(Some(PageCursor::After(vehicle(2))));
        let past = OrderedCandidates::new(vehicles(10).split_off(3), &after, CandidateExtent::Complete);
        assert_eq!(past.looked_up(), None);
        assert_eq!(past.order(), ReadOrder::Ascending);
        let before = PageStart::Cursor(Some(PageCursor::Before(vehicle(7))));
        let mut descending = vehicles(7);
        descending.reverse();
        let before_cursor = OrderedCandidates::new(descending, &before, CandidateExtent::Complete);
        assert_eq!(before_cursor.looked_up(), None);
        assert_eq!(before_cursor.order(), ReadOrder::Descending);
    }

    /// The first page of a cursor walk and the from-end page are read from
    /// an end of the identifier order, so their complete candidates are
    /// every one there is.
    #[test]
    fn complete_candidates_read_from_either_end_are_looked_up() {
        for start in [PageStart::Cursor(None), PageStart::Cursor(Some(PageCursor::End)), PageStart::Offset(30)] {
            let complete = OrderedCandidates::new(vehicles(10), &start, CandidateExtent::Complete);
            assert_eq!(complete.looked_up().map(<[Identifier]>::to_vec), Some(vehicles(10)), "{start:?}");
        }
    }
}
