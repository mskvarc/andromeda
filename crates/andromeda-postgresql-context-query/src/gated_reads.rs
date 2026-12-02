//! The index reads of a gated page, by where the page tries each beside its
//! walks.
//!
//! A term's read is tried after the walks and, when a B-tree counts the
//! entries bounding its candidates, before them as well. The leading branch
//! opens only when the term's entries number at most the short walk's length,
//! and the entries bound the candidates from above, so an open branch's
//! candidates number no more than that length. Whether the trailing read's
//! bound admits as many is checked for each read ([`leading_candidates`]).
//! When it does, the CTE the trailing read stores holds every candidate, and
//! the leading read takes their keys from it rather than rendering them a
//! second time. When it does not, the CTE can miss some, and the leading read
//! renders its own.
//!
//! A term whose trailing read the page leaves out, for the carriers of
//! `attrs` that answer in its place, takes the candidates into its leading
//! read. A read taken whole ends the reads after the walks, and no read with
//! entries follows one: the terms stop at their first hop, and the reads of a
//! geo-query, a `scopeQ` and the carriers are bounded.
//!
//! A read's candidates are its term's matches, or a set that holds them and
//! leaves the term to the walks' probe: the box hits of a geo-query, which
//! hold every Entity meeting the relation and more. The branch of each cuts
//! the page from its candidates as its [`IndexCut`] says. A term's read
//! after the walks sorts its matches, or chooses between sorting them and
//! walking the selection past one hash of them when the page offers the walk
//! ([`HashedWalk`]). A read with entries is a term's, whose leading branch
//! sorts its matches ([`CountedRead`]).

use crate::walked_cut::HashedWalk;
use andromeda_postgresql_query::one_time_gate::{CandidateBound, candidates::Candidates};
use andromeda_postgresql_schema::current::Entities;
use sea_query::{Condition, SelectStatement};

/// How an index branch cuts the page from its read's candidates.
pub(crate) enum IndexCut {
    /// The branch narrows the selection to the candidates and sorts those
    /// this condition keeps: every filter the candidates do not answer. Its
    /// rows carry the total, since the branch reads every candidate before it
    /// cuts the window.
    Sorted(Condition),
    /// The branch walks the selection narrowed to the candidates in page
    /// order, as the page's full walk walks it, each Entity probed and tested
    /// as the walks probe and test it, and stops once the page is full. For
    /// candidates that hold every match of the walks' probe and Entities that
    /// fail it besides, on a page whose rows carry no total: the branch sees
    /// part of the candidates, so its rows carry none.
    Walked,
    /// Two branches, of which the stored verdict opens one: the walk of the
    /// selection past one hash of the candidates, or the sorted cut.
    Chosen(ChosenCut),
}

impl IndexCut {
    /// The cut of a term's read whose candidates are its matches: sorted
    /// under `sorted`, every filter the candidates do not answer, or chosen
    /// between that and `walked` when the page offers the walk.
    pub(crate) fn of_term(sorted: Condition, walked: Option<HashedWalk>) -> IndexCut {
        match walked {
            Some(walked) => IndexCut::Chosen(ChosenCut { sorted, walked }),
            None => IndexCut::Sorted(sorted),
        }
    }
}

/// The two cuts of a term's matches on a page whose rows carry no total, in
/// identifier order, of a selection the census counts: the selection walked
/// past one hash of the candidates, or the candidates sorted, as the verdict
/// stored beside their count decides.
///
/// The verdict weighs the candidates' count, so it needs a read bounded below
/// every candidate. A read taken whole stores no count, and its branch sorts
/// the candidates.
pub(crate) struct ChosenCut {
    /// Every filter the candidates do not answer, which the sorted branch
    /// sorts them under.
    pub(crate) sorted: Condition,
    /// The walk past the candidates' hash and how the verdict weighs it.
    pub(crate) walked: HashedWalk,
}

/// One read of a gated page's index step.
pub(crate) struct IndexRead {
    /// The candidates, unbounded: `SELECT "entity_key" …`.
    pub(crate) candidates: SelectStatement,
    /// The most candidates the read hands the page; past it the page tries
    /// the next read, and a read taking them whole is the last one.
    pub(crate) bound: CandidateBound,
    /// How the read's branch cuts the page from the candidates.
    pub(crate) cut: IndexCut,
}

/// A read a gated page tries before its walks, which counts the index
/// entries bounding a term's candidates up to one past the short walk's
/// length.
///
/// Within that length the candidates number no more, and cutting the page
/// from them probes no more Entities than the short walk would, so the page
/// reads them and answers without walking. Past it the page walks, having
/// read no candidate.
pub(crate) struct LeadingRead {
    /// The index entries bounding the candidates, unbounded, as `SELECT * …`.
    pub(crate) entries: SelectStatement,
    /// The candidates, as `SELECT "entity_key" …`: the keys the CTE of the
    /// term's trailing read stores when it holds every candidate an open
    /// branch can have ([`leading_candidates`]), else every candidate,
    /// unbounded.
    pub(crate) candidates: SelectStatement,
    /// Every filter the candidates do not answer, which the branch sorts the
    /// candidates under.
    pub(crate) narrowed: Condition,
}

/// A term's read that a gated page tries before its walks and once they fell
/// short, a B-tree counting the index entries bounding its candidates.
///
/// The candidates are the term's matches, so the leading branch sorts them
/// under the filters they do not answer, and the read after the walks sorts
/// them too unless the page offers the walk past them.
pub(crate) struct CountedRead {
    /// The read before the walks, its candidates every candidate, unbounded,
    /// which the read after the walks takes up to `bound`.
    pub(crate) leading: LeadingRead,
    /// The most candidates the read after the walks hands the page.
    pub(crate) bound: CandidateBound,
    /// The walk past the candidates the read after the walks chooses beside
    /// sorting them, `None` when the page offers none.
    pub(crate) hashed: Option<HashedWalk>,
}

/// One read of a gated page, by where the page tries it beside its walks.
pub(crate) enum GatedRead {
    /// Tried once the walks fell short of the page, and never before them.
    AfterWalks(IndexRead),
    /// Tried before the walks, a B-tree counting the entries bounding its
    /// candidates, and once they fell short of the page.
    Counted(CountedRead),
    /// Tried before the walks alone, the page having left its trailing read
    /// out behind a read that answers.
    BeforeWalks(LeadingRead),
}

impl GatedRead {
    /// The bound of the read after the walks, `None` for a read before them
    /// alone.
    pub(crate) const fn bound(&self) -> Option<CandidateBound> {
        match self {
            GatedRead::AfterWalks(IndexRead { bound, .. }) | GatedRead::Counted(CountedRead { bound, .. }) => Some(*bound),
            GatedRead::BeforeWalks(_) => None,
        }
    }

    /// What a page that leaves the read after the walks out keeps of this
    /// one: its read before them, which then reads every candidate, `None`
    /// when it has none.
    pub(crate) fn left_out(self) -> Option<GatedRead> {
        match self {
            GatedRead::AfterWalks(_) => None,
            GatedRead::Counted(CountedRead { leading, .. }) | GatedRead::BeforeWalks(leading) => Some(GatedRead::BeforeWalks(leading)),
        }
    }
}

/// The index reads of a gated page, in the order it tries them.
pub(crate) struct GatedReads(pub(crate) Vec<GatedRead>);

impl GatedReads {
    /// `reads`, each tried once the walks fell short.
    pub(crate) fn after_walks(reads: Vec<IndexRead>) -> GatedReads {
        GatedReads(reads.into_iter().map(GatedRead::AfterWalks).collect())
    }
}

/// A read a gated page tries once its walks fell short, and the CTE it
/// stores its candidates as.
pub(crate) struct TrailingRead {
    /// The CTE holding the candidates, named by the read's place among the
    /// reads after the walks.
    pub(crate) stored: Candidates,
    /// The read.
    pub(crate) read: IndexRead,
}

/// The reads of a gated page by where it tries them.
#[derive(Default)]
pub(crate) struct PageReads {
    /// The reads tried before the walks, in turn.
    pub(crate) leading: Vec<LeadingRead>,
    /// The reads tried in turn once the walks fell short of the page, up to
    /// the first taken whole.
    pub(crate) trailing: Vec<TrailingRead>,
}

/// The reads `reads` lists, by where a page whose short walk is `short`
/// Entities long tries them: after the walks each read up to the first taken
/// whole, which leaves every read past it out ([`GatedRead::left_out`]),
/// each storing its candidates as the [`Candidates`] at its place among them,
/// and before them each read with entries, in turn, its candidates read as
/// [`leading_candidates`] says when its trailing read is tried.
pub(crate) fn page_reads(reads: GatedReads, short: u64) -> PageReads {
    let GatedReads(mut reads) = reads;
    let tried = reads
        .iter()
        .position(|read| read.bound() == Some(CandidateBound::Whole))
        .map_or(reads.len(), |whole| whole + 1);
    let left_out = reads.split_off(tried);
    let mut page = PageReads::default();
    for read in reads.into_iter().chain(left_out.into_iter().filter_map(GatedRead::left_out)) {
        let stored = Candidates::at(page.trailing.len());
        match read {
            GatedRead::AfterWalks(read) => page.trailing.push(TrailingRead { stored, read }),
            GatedRead::Counted(CountedRead { leading, bound, hashed }) => {
                let LeadingRead { entries, candidates, narrowed } = leading;
                page.leading.push(LeadingRead {
                    entries,
                    candidates: leading_candidates(&candidates, bound, stored, short),
                    // clone: the trailing read sorts its candidates under this condition too
                    narrowed: narrowed.clone(),
                });
                let read = IndexRead {
                    candidates,
                    bound,
                    cut: IndexCut::of_term(narrowed, hashed),
                };
                page.trailing.push(TrailingRead { stored, read });
            }
            GatedRead::BeforeWalks(read) => page.leading.push(read),
        }
    }
    page
}

/// The candidates the leading read of a term takes whose trailing read takes
/// `candidates` up to `bound`, storing them as `stored`: the keys `stored`
/// holds when `bound` admits `short` candidates, else every candidate.
///
/// A leading branch opens only when its term's entries number at most
/// `short`, and the entries bound the candidates from above, so the
/// candidates of an open branch number at most `short`: a read whose bound
/// admits as many holds every one of them in its CTE.
fn leading_candidates(candidates: &SelectStatement, bound: CandidateBound, stored: Candidates, short: u64) -> SelectStatement {
    if bound.admits(short) {
        stored.keys(Entities::EntityKey)
    } else {
        // clone: the trailing read takes the same candidates under its own bound
        candidates.clone()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        gated_reads::{ChosenCut, CountedRead, GatedRead, GatedReads, IndexCut, IndexRead, LeadingRead, PageReads, TrailingRead, page_reads},
        walked_cut::HashedWalk,
    };
    use andromeda_postgresql_query::one_time_gate::{CandidateBound, candidates::Candidates};
    use andromeda_postgresql_schema::current::Entities;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Condition, Query, SelectStatement};

    fn candidates(name: &str) -> SelectStatement {
        Query::select().column(Entities::EntityKey).from(Alias::new(name)).take()
    }

    fn read(name: &str, bound: CandidateBound) -> IndexRead {
        IndexRead {
            candidates: candidates(name),
            bound,
            cut: IndexCut::Sorted(Condition::all()),
        }
    }

    fn counted(name: &str, bound: CandidateBound) -> GatedRead {
        counted_beside(name, bound, None)
    }

    fn counted_beside(name: &str, bound: CandidateBound, hashed: Option<HashedWalk>) -> GatedRead {
        GatedRead::Counted(CountedRead {
            leading: LeadingRead {
                entries: Query::select().from(Alias::new(format!("{name}_entries"))).take(),
                candidates: candidates(name),
                narrowed: Condition::all(),
            },
            bound,
            hashed,
        })
    }

    fn split(reads: Vec<GatedRead>, short: u64) -> (Vec<SelectStatement>, Vec<SelectStatement>) {
        let PageReads { leading, trailing } = page_reads(GatedReads(reads), short);
        (
            leading.into_iter().map(|read| read.candidates).collect(),
            trailing.into_iter().map(|trailing| trailing.read.candidates).collect(),
        )
    }

    #[test]
    fn each_trailing_read_stores_its_candidates_at_its_place_among_them() {
        let reads = vec![
            GatedRead::AfterWalks(read("geo", CandidateBound::AtMost(10_000))),
            counted("term", CandidateBound::AtMost(10_000)),
            GatedRead::AfterWalks(read("hop", CandidateBound::Whole)),
        ];
        let stored: Vec<Candidates> = page_reads(GatedReads(reads), 1000)
            .trailing
            .into_iter()
            .map(|trailing| trailing.stored)
            .collect();
        assert_eq!(stored, [Candidates::at(0), Candidates::at(1), Candidates::at(2)]);
    }

    /// The filter's read, tried first, stores its candidates as `candidates`,
    /// so the term's read stores them as `candidates_2`.
    #[test]
    fn a_leading_read_takes_the_keys_its_trailing_read_stores_at_that_reads_place() {
        let reads = vec![
            GatedRead::AfterWalks(read("filter", CandidateBound::AtMost(10_000))),
            counted("term", CandidateBound::AtMost(10_000)),
        ];
        assert_eq!(
            split(reads, 1000),
            (
                vec![Candidates::at(1).keys(Entities::EntityKey)],
                vec![candidates("filter"), candidates("term")]
            )
        );
    }

    /// Candidates read up to 501 can miss some of the 1 000 an open leading
    /// branch may have, so that branch reads its own.
    #[test]
    fn a_trailing_read_bounded_below_the_short_walk_leaves_the_leading_read_its_own_candidates() {
        let reads = || vec![counted("term", CandidateBound::AtMost(500))];
        assert_eq!(split(reads(), 1000), (vec![candidates("term")], vec![candidates("term")]));
        assert_eq!(
            split(reads(), 500),
            (vec![Candidates::FIRST.keys(Entities::EntityKey)], vec![candidates("term")])
        );
    }

    #[test]
    fn the_reads_past_one_taken_whole_keep_only_their_leading_reads_with_their_own_candidates() {
        let reads = vec![
            counted("first", CandidateBound::AtMost(10_000)),
            GatedRead::AfterWalks(read("hop", CandidateBound::Whole)),
            GatedRead::AfterWalks(read("pattern", CandidateBound::AtMost(10_000))),
            counted("last", CandidateBound::AtMost(10_000)),
        ];
        assert_eq!(
            split(reads, 1000),
            (
                vec![Candidates::FIRST.keys(Entities::EntityKey), candidates("last")],
                vec![candidates("first"), candidates("hop")]
            )
        );
    }

    #[test]
    fn a_read_before_the_walks_alone_keeps_its_place_among_the_leading_reads() {
        let before = counted("before", CandidateBound::AtMost(10_000)).left_out().expect("a counted read leads");
        let reads = vec![
            counted("first", CandidateBound::AtMost(10_000)),
            before,
            counted("last", CandidateBound::AtMost(10_000)),
        ];
        assert_eq!(
            split(reads, 1000),
            (
                vec![
                    Candidates::FIRST.keys(Entities::EntityKey),
                    candidates("before"),
                    Candidates::at(1).keys(Entities::EntityKey)
                ],
                vec![candidates("first"), candidates("last")]
            )
        );
    }

    #[test]
    fn a_walked_read_keeps_its_walk_and_a_counted_read_sorts_after_the_walks() {
        let walked = IndexRead {
            candidates: candidates("geo"),
            bound: CandidateBound::AtMost(10_000),
            cut: IndexCut::Walked,
        };
        let reads = vec![GatedRead::AfterWalks(walked), counted("term", CandidateBound::AtMost(10_000))];
        let trailing = page_reads(GatedReads(reads), 1000).trailing;
        assert!(
            matches!(
                trailing.as_slice(),
                [
                    TrailingRead {
                        read: IndexRead { cut: IndexCut::Walked, .. },
                        ..
                    },
                    TrailingRead {
                        read: IndexRead { cut: IndexCut::Sorted(_), .. },
                        ..
                    },
                ]
            ),
            "a geo read walks its box hits and a term's read sorts its matches"
        );
    }

    /// A counted read the page offers the walk past its candidates chooses
    /// its cut after the walks, and keeps its sorted leading read; without
    /// the walk it sorts after the walks as well.
    #[test]
    fn a_counted_read_with_a_hashed_walk_chooses_its_trailing_cut() {
        let hashed = HashedWalk {
            probe: Condition::all(),
            members: Box::new(Query::select().from(Alias::new("census")).take()),
            weight: 909,
        };
        let reads = vec![
            counted_beside("chosen", CandidateBound::AtMost(10_000), Some(hashed)),
            counted("sorted", CandidateBound::AtMost(10_000)),
        ];
        let PageReads { leading, trailing } = page_reads(GatedReads(reads), 1000);
        assert_eq!(leading.len(), 2);
        assert!(
            matches!(
                trailing.as_slice(),
                [
                    TrailingRead {
                        read: IndexRead {
                            cut: IndexCut::Chosen(ChosenCut {
                                walked: HashedWalk { weight: 909, .. },
                                ..
                            }),
                            ..
                        },
                        ..
                    },
                    TrailingRead {
                        read: IndexRead { cut: IndexCut::Sorted(_), .. },
                        ..
                    },
                ]
            ),
            "the read offered the walk chooses its cut and the other sorts"
        );
    }

    #[test]
    fn a_left_out_read_without_entries_is_read_nowhere() {
        assert!(GatedRead::AfterWalks(read("pattern", CandidateBound::AtMost(10_000))).left_out().is_none());
    }
}
