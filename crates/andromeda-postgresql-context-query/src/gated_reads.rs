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

use andromeda_postgresql_query::one_time_gate::{CandidateBound, candidates::Candidates};
use andromeda_postgresql_schema::current::Entities;
use sea_query::{Condition, SelectStatement};

/// One read of a gated page's index step.
pub(crate) struct IndexRead {
    /// The candidates, unbounded: `SELECT "entity_key" …`.
    pub(crate) candidates: SelectStatement,
    /// The most candidates the read hands the page; past it the page tries
    /// the next read, and a read taking them whole is the last one.
    pub(crate) bound: CandidateBound,
    /// Every filter the candidates do not answer.
    pub(crate) narrowed: Condition,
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
    /// Every filter the candidates do not answer.
    pub(crate) narrowed: Condition,
}

/// One read of a gated page, by where the page tries it beside its walks.
pub(crate) enum GatedRead {
    /// Tried once the walks fell short of the page, and before them as well
    /// when a B-tree counts the entries bounding its candidates.
    AfterWalks {
        /// The read after the walks.
        read: IndexRead,
        /// The index entries bounding the candidates, unbounded, as `SELECT *
        /// …`, which a read before the walks counts; `None` when no B-tree's
        /// entries bound them.
        entries: Option<SelectStatement>,
    },
    /// Tried before the walks alone, the page having left its trailing read
    /// out behind a read that answers.
    BeforeWalks(LeadingRead),
}

impl GatedRead {
    /// `read`, tried once the walks fell short and never before them.
    pub(crate) const fn after_walks(read: IndexRead) -> GatedRead {
        GatedRead::AfterWalks { read, entries: None }
    }

    /// The bound of the read after the walks, `None` for a read before them
    /// alone.
    pub(crate) const fn bound(&self) -> Option<CandidateBound> {
        match self {
            GatedRead::AfterWalks { read, .. } => Some(read.bound),
            GatedRead::BeforeWalks(_) => None,
        }
    }

    /// What a page that leaves the read after the walks out keeps of this
    /// one: its read before them, which then reads every candidate, `None`
    /// when it has none.
    pub(crate) fn left_out(self) -> Option<GatedRead> {
        match self {
            GatedRead::AfterWalks { read, entries } => entries.map(|entries| {
                GatedRead::BeforeWalks(LeadingRead {
                    entries,
                    candidates: read.candidates,
                    narrowed: read.narrowed,
                })
            }),
            GatedRead::BeforeWalks(read) => Some(GatedRead::BeforeWalks(read)),
        }
    }
}

/// The index reads of a gated page, in the order it tries them.
pub(crate) struct GatedReads(pub(crate) Vec<GatedRead>);

impl GatedReads {
    /// `reads`, each tried once the walks fell short.
    pub(crate) fn after_walks(reads: Vec<IndexRead>) -> GatedReads {
        GatedReads(reads.into_iter().map(GatedRead::after_walks).collect())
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
        match read {
            GatedRead::AfterWalks { read, entries } => {
                let stored = Candidates::at(page.trailing.len());
                if let Some(entries) = entries {
                    page.leading.push(LeadingRead {
                        entries,
                        candidates: leading_candidates(&read, stored, short),
                        // clone: the trailing read filters its candidates under this condition too
                        narrowed: read.narrowed.clone(),
                    });
                }
                page.trailing.push(TrailingRead { stored, read });
            }
            GatedRead::BeforeWalks(read) => page.leading.push(read),
        }
    }
    page
}

/// The candidates the leading read of `read`'s term takes, `read` storing
/// them as `stored`: the keys `stored` holds when `read`'s bound admits
/// `short` candidates, else every candidate `read` names.
///
/// A leading branch opens only when its term's entries number at most
/// `short`, and the entries bound the candidates from above, so the
/// candidates of an open branch number at most `short`: a read whose bound
/// admits as many holds every one of them in its CTE.
fn leading_candidates(read: &IndexRead, stored: Candidates, short: u64) -> SelectStatement {
    if read.bound.admits(short) {
        stored.keys(Entities::EntityKey)
    } else {
        // clone: the trailing read takes the same candidates under its own bound
        read.candidates.clone()
    }
}

#[cfg(test)]
mod tests {
    use crate::gated_reads::{GatedRead, GatedReads, IndexRead, PageReads, page_reads};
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
            narrowed: Condition::all(),
        }
    }

    fn counted(name: &str, bound: CandidateBound) -> GatedRead {
        GatedRead::AfterWalks {
            read: read(name, bound),
            entries: Some(Query::select().from(Alias::new(format!("{name}_entries"))).take()),
        }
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
            GatedRead::after_walks(read("geo", CandidateBound::AtMost(10_000))),
            counted("term", CandidateBound::AtMost(10_000)),
            GatedRead::after_walks(read("hop", CandidateBound::Whole)),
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
            GatedRead::after_walks(read("filter", CandidateBound::AtMost(10_000))),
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
            GatedRead::after_walks(read("hop", CandidateBound::Whole)),
            GatedRead::after_walks(read("pattern", CandidateBound::AtMost(10_000))),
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
    fn a_left_out_read_without_entries_is_read_nowhere() {
        assert!(GatedRead::after_walks(read("pattern", CandidateBound::AtMost(10_000))).left_out().is_none());
    }
}
