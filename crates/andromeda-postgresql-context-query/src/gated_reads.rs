//! The index reads of a gated page, by where the page tries each beside its
//! walks.
//!
//! A term's read is tried after the walks and, when a B-tree counts the
//! entries bounding its candidates, before them as well. The leading branch
//! opens only when the term's entries number at most the short walk's length,
//! and the entries bound the candidates from above, so an open branch's
//! candidates number no more than that length. Whether the trailing read's
//! bound admits as many is checked for each read ([`LeadingBranch::of_term`]).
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
//! sorts its matches ([`CountedRead`]). The first keyed term's read with
//! entries, beside a second keyed term, also hands the page its walk to try
//! before the short walk
//! ([`HashedLead`]), and keeps its chosen cut after the walks for the page
//! whose candidates' table changed too much for that lead.

use crate::{leading_branch::LeadingBranch, walked_cut::HashedWalk};
use andromeda_postgresql_query::one_time_gate::{
    CandidateBound,
    candidates::{CandidateForm, Candidates},
};
use sea_query::{Condition, SelectStatement};
use std::iter::{once, repeat};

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
    /// The chosen cut of the first keyed term's matches, whose walk the page
    /// also tries before its short walk ([`HashedLead`]), behind the same
    /// verdict and the stored row on whether the candidates' table settled.
    Led(ChosenCut),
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

    /// The cut of a counted term's read after the walks, sorted under
    /// `sorted` as `cut` says or chosen between that and the walk `cut`
    /// holds.
    fn of_counted(sorted: Condition, cut: CountedCut) -> IndexCut {
        match cut {
            CountedCut::Sorted => IndexCut::Sorted(sorted),
            CountedCut::Chosen(walked) => IndexCut::Chosen(ChosenCut { sorted, walked }),
            CountedCut::Led(walked) => IndexCut::Led(ChosenCut { sorted, walked }),
        }
    }
}

/// How a counted term's read after the walks cuts the term's matches.
pub(crate) enum CountedCut {
    /// Sorted: the page offers no walk past them.
    Sorted,
    /// Chosen between the walk past one hash of them and the sorted cut.
    Chosen(HashedWalk),
    /// Chosen as well, its walk also tried before the short walk: the cut of
    /// the first keyed term's matches.
    Led(HashedWalk),
}

impl CountedCut {
    /// The cut of a counted term read `led` among the terms, `walked` the walk
    /// past its matches the page offers, `None` when it offers none.
    pub(crate) fn of(walked: Option<HashedWalk>, led: TermLead) -> CountedCut {
        match (walked, led) {
            (None, TermLead::Leads | TermLead::Follows) => CountedCut::Sorted,
            (Some(walked), TermLead::Leads) => CountedCut::Led(walked),
            (Some(walked), TermLead::Follows) => CountedCut::Chosen(walked),
        }
    }
}

/// Whether a keyed term's walk past its matches can lead the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TermLead {
    /// The first of two or more keyed terms.
    Leads,
    /// A later keyed term, or the only one.
    Follows,
}

impl TermLead {
    /// The place of each of `terms` keyed terms in their read order.
    ///
    /// Only the first of two or more keyed terms leads. The lead reads up to
    /// [`CANDIDATE_BOUND`](crate::keyed_page::CANDIDATE_BOUND) + 1 candidates
    /// of its term before the short walk, which fills the page of a common
    /// term alone among the keyed terms within its first members: among
    /// Sensors the page of `active==true` takes 0.41 ms walked and 3.48 ms
    /// once the lead's candidates are read first.
    pub(crate) fn of_terms(terms: usize) -> impl Iterator<Item = TermLead> {
        let first = match terms {
            0 | 1 => TermLead::Follows,
            _ => TermLead::Leads,
        };
        once(first).chain(repeat(TermLead::Follows)).take(terms)
    }
}

/// The walk past the first keyed term's matches that a page tries after its
/// leading reads and before its short walk: the candidates the term's read
/// after the walks stores, the bound it reads them up to, and what each
/// member among them is probed for.
#[derive(Clone, Copy)]
pub(crate) struct HashedLead<'r> {
    /// The CTE the term's read after the walks stores the candidates in,
    /// beside their count, the verdict and the row on whether their table
    /// settled.
    pub(crate) stored: Candidates,
    /// How the read stores the candidates ([`IndexRead::form`]).
    pub(crate) form: CandidateForm,
    /// The most candidates the read hands the page.
    pub(crate) most: u64,
    /// `q` without the term, and the geo-query beside it when the page has
    /// one, over each walked member.
    pub(crate) probe: &'r Condition,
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

impl IndexRead {
    /// How the read stores its candidates, which every reader of them
    /// follows: the first keyed term's bounded read as one array, which its
    /// lead, its leading branch, the verdict's sample and both branches of
    /// its cut take without collecting the keys again, every other read as
    /// rows.
    pub(crate) const fn form(&self) -> CandidateForm {
        match (&self.cut, self.bound) {
            (IndexCut::Led(_), CandidateBound::AtMost(_)) => CandidateForm::Array,
            (IndexCut::Led(_), CandidateBound::Whole)
            | (IndexCut::Sorted(_) | IndexCut::Walked | IndexCut::Chosen(_), CandidateBound::AtMost(_) | CandidateBound::Whole) => CandidateForm::Rows,
        }
    }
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
    /// The candidates, as `SELECT "entity_key" …`, unbounded. A page that
    /// also reads them after its walks lets its leading branch take the keys
    /// that read stores instead ([`LeadingBranch::of_term`]).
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
    /// How the read after the walks cuts the candidates, and whether its walk
    /// past them also leads the page.
    pub(crate) cut: CountedCut,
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

impl TrailingRead {
    /// The walk past this read's candidates that leads the page, when its cut
    /// is the first keyed term's and its read is bounded.
    pub(crate) const fn lead(&self) -> Option<HashedLead<'_>> {
        match (&self.read.cut, self.read.bound) {
            (IndexCut::Led(ChosenCut { walked, .. }), CandidateBound::AtMost(most)) => Some(HashedLead {
                stored: self.stored,
                form: self.read.form(),
                most,
                probe: &walked.probe,
            }),
            (IndexCut::Led(_), CandidateBound::Whole)
            | (IndexCut::Sorted(_) | IndexCut::Walked | IndexCut::Chosen(_), CandidateBound::AtMost(_) | CandidateBound::Whole) => None,
        }
    }
}

/// The reads of a gated page by where it tries them.
#[derive(Default)]
pub(crate) struct PageReads {
    /// The reads tried before the walks, in turn.
    pub(crate) leading: Vec<LeadingBranch>,
    /// The reads tried in turn once the walks fell short of the page, up to
    /// the first taken whole.
    pub(crate) trailing: Vec<TrailingRead>,
}

/// The reads `reads` lists, by where a page whose short walk is `short`
/// Entities long tries them: after the walks each read up to the first taken
/// whole, which leaves every read past it out ([`GatedRead::left_out`]),
/// each storing its candidates as the [`Candidates`] at its place among them,
/// and before them each read with entries, in turn, its candidates read as
/// [`LeadingBranch::of_term`] says when its trailing read is tried.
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
            GatedRead::Counted(CountedRead { leading, bound, cut }) => {
                let LeadingRead { entries, candidates, narrowed } = leading;
                let read = IndexRead {
                    candidates,
                    bound,
                    // clone: the leading read sorts its candidates under this condition too
                    cut: IndexCut::of_counted(narrowed.clone(), cut),
                };
                page.leading.push(LeadingBranch::of_term(entries, &read, stored, narrowed, short));
                page.trailing.push(TrailingRead { stored, read });
            }
            GatedRead::BeforeWalks(read) => page.leading.push(LeadingBranch::reading(read)),
        }
    }
    page
}

#[cfg(test)]
mod tests {
    use crate::{
        gated_reads::{
            ChosenCut,
            CountedCut,
            CountedRead,
            GatedRead,
            GatedReads,
            IndexCut,
            IndexRead,
            LeadingRead,
            PageReads,
            TermLead,
            TrailingRead,
            page_reads,
        },
        walked_cut::HashedWalk,
    };
    use andromeda_postgresql_query::one_time_gate::{
        CandidateBound,
        candidates::{CandidateForm, Candidates},
    };
    use andromeda_postgresql_schema::current::Entities;
    use andromeda_postgresql_seaquery::pg_array::array_of_subquery;
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Condition, Query, SelectStatement, SimpleExpr};

    fn candidates(name: &str) -> SelectStatement {
        Query::select().column(Entities::EntityKey).from(Alias::new(name)).take()
    }

    /// The array a leading branch reads its own candidates `name` yields as.
    fn read_keys(name: &str) -> SimpleExpr {
        array_of_subquery(candidates(name))
    }

    /// The array a leading branch reads the keys `stored` holds as rows as.
    fn stored_keys(stored: Candidates) -> SimpleExpr {
        stored.array(CandidateForm::Rows, Entities::EntityKey)
    }

    fn read(name: &str, bound: CandidateBound) -> IndexRead {
        IndexRead {
            candidates: candidates(name),
            bound,
            cut: IndexCut::Sorted(Condition::all()),
        }
    }

    fn counted(name: &str, bound: CandidateBound) -> GatedRead {
        counted_beside(name, bound, CountedCut::Sorted)
    }

    fn counted_beside(name: &str, bound: CandidateBound, cut: CountedCut) -> GatedRead {
        GatedRead::Counted(CountedRead {
            leading: LeadingRead {
                entries: Query::select().from(Alias::new(format!("{name}_entries"))).take(),
                candidates: candidates(name),
                narrowed: Condition::all(),
            },
            bound,
            cut,
        })
    }

    /// The walk past a read's candidates weighed for a page of a hundred and
    /// its lookahead.
    fn hashed() -> HashedWalk {
        HashedWalk {
            probe: Condition::all(),
            members: Box::new(Query::select().from(Alias::new("census")).take()),
            weight: 909,
        }
    }

    fn split(reads: Vec<GatedRead>, short: u64) -> (Vec<SimpleExpr>, Vec<SelectStatement>) {
        let PageReads { leading, trailing } = page_reads(GatedReads(reads), short);
        (
            leading.into_iter().map(|read| read.keys).collect(),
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
            (vec![stored_keys(Candidates::at(1))], vec![candidates("filter"), candidates("term")])
        );
    }

    /// Candidates read up to 501 can miss some of the 1 000 an open leading
    /// branch may have, so that branch reads its own.
    #[test]
    fn a_trailing_read_bounded_below_the_short_walk_leaves_the_leading_read_its_own_candidates() {
        let reads = || vec![counted("term", CandidateBound::AtMost(500))];
        assert_eq!(split(reads(), 1000), (vec![read_keys("term")], vec![candidates("term")]));
        assert_eq!(split(reads(), 500), (vec![stored_keys(Candidates::FIRST)], vec![candidates("term")]));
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
                vec![stored_keys(Candidates::FIRST), read_keys("last")],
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
                vec![stored_keys(Candidates::FIRST), read_keys("before"), stored_keys(Candidates::at(1))],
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
        let reads = vec![
            counted_beside("chosen", CandidateBound::AtMost(10_000), CountedCut::of(Some(hashed()), TermLead::Follows)),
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

    /// The first keyed term's read, after the geo read, stores its
    /// candidates as `candidates_2` and leads the page with the walk past
    /// them; a later term's read only chooses its cut, and the first term
    /// without a walk to offer leads nothing.
    #[test]
    fn the_first_terms_counted_read_leads_with_its_hashed_walk() {
        let walked = IndexRead {
            candidates: candidates("geo"),
            bound: CandidateBound::AtMost(10_000),
            cut: IndexCut::Walked,
        };
        let reads = vec![
            GatedRead::AfterWalks(walked),
            counted_beside("first", CandidateBound::AtMost(10_000), CountedCut::of(Some(hashed()), TermLead::Leads)),
            counted_beside("later", CandidateBound::AtMost(10_000), CountedCut::of(Some(hashed()), TermLead::Follows)),
        ];
        let PageReads { trailing, .. } = page_reads(GatedReads(reads), 1000);
        let leads: Vec<(Candidates, u64)> = trailing.iter().filter_map(TrailingRead::lead).map(|lead| (lead.stored, lead.most)).collect();
        assert_eq!(leads, [(Candidates::at(1), 10_000)]);
        assert!(matches!(trailing[1].read.cut, IndexCut::Led(_)), "the first term's read keeps its chosen cut");
        assert!(matches!(trailing[2].read.cut, IndexCut::Chosen(_)), "a later term's read chooses its cut");
        let unoffered = vec![counted_beside("first", CandidateBound::AtMost(10_000), CountedCut::of(None, TermLead::Leads))];
        assert!(
            page_reads(GatedReads(unoffered), 1000)
                .trailing
                .iter()
                .all(|trailing| trailing.lead().is_none())
        );
    }

    /// The first of two or more keyed terms leads and every other follows;
    /// a term alone follows.
    #[test]
    fn only_the_first_of_two_or_more_keyed_terms_leads() {
        let places = |terms: usize| TermLead::of_terms(terms).collect::<Vec<_>>();
        assert_eq!(places(0), []);
        assert_eq!(places(1), [TermLead::Follows]);
        assert_eq!(places(2), [TermLead::Leads, TermLead::Follows]);
        assert_eq!(places(3), [TermLead::Leads, TermLead::Follows, TermLead::Follows]);
    }

    #[test]
    fn a_left_out_read_without_entries_is_read_nowhere() {
        assert!(GatedRead::AfterWalks(read("pattern", CandidateBound::AtMost(10_000))).left_out().is_none());
    }
}
