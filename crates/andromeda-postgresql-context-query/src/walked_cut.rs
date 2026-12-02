//! The walked cut of a keyed term's read: the selection walked in page order
//! past one hash of the term's candidates, which a stored verdict chooses
//! over the sorted cut when the census and a sample of the candidates say
//! the walk takes less time.
//!
//! A term read after the walks narrows the page to its candidates, and the
//! sorted cut looks every candidate up, probes it for the rest of the filter
//! and sorts what is left before it cuts the window, so its work grows with
//! the candidates while the page stays the same. The walked cut visits the
//! selection's members in page order, index-only through the type
//! membership, keeps a member when its key is among the candidates, probes
//! only the members it keeps for every filter the candidates do not answer,
//! and stops once the page is full. Among 20 000 and 100 000 Vehicles beside
//! a geo-query, one in a hundred carrying a rare `tag`, the sorted cut reads
//! about 8.4 buffers a candidate, 200 and 1 000 of them, so its page grows
//! with the Vehicles.
//!
//! The membership is a hashed subplan on the walk's scan of the members
//! ([`among`]): kept off a semi join, which would hash the candidates against
//! every member and sort the walk after it, and off the probe, where the
//! nested loop and the probe would run for every member walked rather than
//! only for every member kept.
//!
//! The walk wins when the matches are many: it passes `members / matches`
//! members per match the page needs, where the sorted cut costs each
//! candidate. The candidates' count is known only once the bounded read ran,
//! and how many of them the rest of the filter keeps only once some are
//! probed, so the statement weighs both cuts in a one-row CTE beside the
//! count ([`CutChoice`]). The census count of the selection's types stands
//! for the members, and the first 64 candidates, each looked up by key among
//! the selection's members and tested and probed as the walk tests and probes
//! a member ([`sampled_matches`]), for the share of the candidates that
//! match. Each cut is a branch of its own behind the verdict. The weights are
//! the time each cut takes, as the walk spends it on every member and the
//! sorted cut on every candidate: about 0.09 µs a member passed
//! ([`MEMBER_CENTIMICROS`]) and about 5.5 µs a candidate
//! ([`CANDIDATE_CENTIMICROS`]).
//!
//! The walk is the page's full walk narrowed to the candidates, so the
//! cursor, the offset, the streams of several types and the window cut are
//! the full walk's, and it returns the plain page's rows. It is offered only
//! where that holds and its verdict can be weighed: a page whose rows carry
//! no total, with no `orderBy`, so page order is identifier order, over a
//! selection whose types the census counts, from a read bounded below every
//! candidate.
//!
//! [`among`]: andromeda_postgresql_query::one_time_gate::among
//! [`CutChoice`]: andromeda_postgresql_query::one_time_gate::cut_choice::CutChoice

use crate::{
    census_total::{census_count, covering_type_keys},
    entity_conditions::{EntityConditions, all_of},
    gated_page::{GatedColumns, PageSource},
    geo_page::geo_probe,
    page_walk::{PageWalk, walked_rows},
    walk_fences::probed,
    walk_selection::every_in_page_order,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::{compiled_filter::CompiledFilter, reading::term_reading::TermReading},
    geo::compiled_geo_query::CompiledGeoQuery,
    page_window::PageStart,
};
use andromeda_postgresql_query::{
    error::RenderError,
    one_time_gate::{CandidateBound, narrowed_to},
    q_predicate::{instance_scan::InstanceScan, projection::compile_except},
};
use andromeda_postgresql_seaquery::aggregate::count_all;
use sea_query::{Alias, Condition, Query, SelectStatement};
use std::iter::empty;

/// The time a walk spends per member it passes, in hundredths of a
/// microsecond.
///
/// Among 759 178 GTFS Entities, the page of one stop's departures within an
/// hour reads 1 078 candidates of the stop, of which 69 pass the hour. Its
/// walk past them passes every one of the 719 663 stop times, since fewer
/// than the page's matches exist, and its scan of the members takes 63 to
/// 65.5 ms: about 0.09 µs a member.
pub(crate) const MEMBER_CENTIMICROS: u64 = 9;

/// The time the sorted cut spends per candidate it looks up, in hundredths
/// of a microsecond.
///
/// The sorted cut of the same page takes 5.96 to 5.98 ms over its 1 078
/// candidates, about 5.5 µs a candidate, so a walk passes about 61 members
/// in the time the sorted cut takes for one candidate.
pub(crate) const CANDIDATE_CENTIMICROS: u64 = 550;

/// The time, in hundredths of a microsecond, a walk spends per member it
/// passes, charged for every one of the `need` matches the page needs:
/// [`MEMBER_CENTIMICROS`] for each.
pub(crate) const fn walk_weight(need: u64) -> u64 {
    need.saturating_mul(MEMBER_CENTIMICROS)
}

/// The walked cut of one term's read: what each member among the candidates
/// is probed for, and how the verdict weighs the walk.
pub(crate) struct HashedWalk {
    /// `q` without the term the candidates answer, and the geo-query beside
    /// it when the page has one, over [`walked_rows`].
    pub(crate) probe: Condition,
    /// The census count of the selection's types, `SELECT COALESCE(SUM(…))`,
    /// which bounds the members the walk can pass. Boxed, so a read holding
    /// the walk stays about the size of one that sorts.
    pub(crate) members: Box<SelectStatement>,
    /// What the walk costs per member for every match the page needs, in
    /// hundredths of a microsecond ([`walk_weight`]).
    pub(crate) weight: u64,
}

/// The walked cut of the read of `term`, a term of `q`, on a page of
/// `source` whose rows carry what `columns` asks for, beside the geo-query
/// `geo` when the page reads one, the read bounded as `bound` says. `None`
/// unless the page's rows carry no total, the query has no `orderBy`, the
/// census counts the selection's types and the read is bounded.
///
/// # Errors
///
/// Fails as rendering the geo-query fails: a reference geometry with no EWKB
/// spelling, or `georel=near` naming no distance.
pub(crate) fn hashed_walk(
    source: &PageSource<'_>,
    q: &CompiledFilter,
    term: &TermReading,
    geo: Option<&CompiledGeoQuery>,
    columns: GatedColumns,
    bound: CandidateBound,
) -> Result<Option<HashedWalk>, RenderError> {
    let uncounted = match columns.total {
        CountPolicy::Emit => false,
        CountPolicy::Omit => true,
    };
    let bounded = match bound {
        CandidateBound::AtMost(_) => true,
        CandidateBound::Whole => false,
    };
    let types = covering_type_keys(source.query, source.names).filter(|types| !types.is_empty());
    let Some(types) = types.filter(|_| uncounted && bounded && source.query.ordering.terms.is_empty()) else {
        return Ok(None);
    };
    let walked = walked_rows(source.rows);
    let probe = compile_except(q.reading(), term, &InstanceScan::Walked(&walked), source.names);
    let probe = match geo {
        Some(geo) => geo_probe(source, geo, Some(probe))?,
        None => probe,
    };
    Ok(Some(HashedWalk {
        probe,
        members: Box::new(census_count(&types, source.schema)),
        weight: walk_weight(source.window.need()),
    }))
}

/// `SELECT COUNT(*) FROM (…) AS "sample"`: how many of the candidates
/// `sample` names the walk of `walk` keeps, read as the walk reads its
/// members.
///
/// The candidates are looked up by key among the selection's members under
/// the walk's selectors, so only the current, standing members of the
/// selected types are read, and each one read is tested and probed for
/// `probe` behind the walk's fences. A candidate outside the selection is
/// sampled and never kept. Looked up by key, the sample reads at most its
/// candidates, where the walk passes the members in page order.
///
/// # Errors
///
/// Fails as rendering the page's sort keys fails: a reference geometry with
/// no EWKB spelling, or a distance ordering with no reference geometry.
pub(crate) fn sampled_matches(walk: &PageWalk<'_>, sample: SelectStatement, probe: Condition) -> Result<SelectStatement, RenderError> {
    let source = &walk.source;
    // clone: the walk reads every member it visits under the same filters
    let EntityConditions { selection, tested } = walk.walked.clone();
    let narrowed = all_of(selection).add(narrowed_to(source.rows.entity_key_column(), sample));
    let (members, _) = every_in_page_order(source, source.relations.walked(source.query), narrowed, PageStart::Offset(0))?;
    let kept = probed(source.rows, members.select, empty(), tested, probe, Vec::new());
    Ok(Query::select().expr(count_all()).from_subquery(kept, Alias::new("sample")).take())
}

#[cfg(test)]
mod tests {
    use crate::walked_cut::{CANDIDATE_CENTIMICROS, walk_weight};
    use andromeda_postgresql_query::one_time_gate::cut_choice::SAMPLED_CANDIDATES;
    use pretty_assertions::assert_eq;

    /// Whether the verdict walks `candidates` among `members` for a page
    /// needing `need` matches, `kept` of the sampled candidates passing the
    /// rest of the filter: the inequality the stored verdict tests.
    fn walks(members: u64, candidates: u64, kept: u64, need: u64) -> bool {
        let sampled = candidates.min(SAMPLED_CANDIDATES);
        candidates * candidates * kept * CANDIDATE_CENTIMICROS > members * walk_weight(need) * sampled
    }

    #[test]
    fn the_walk_weight_is_the_member_time_of_every_needed_match() {
        assert_eq!(walk_weight(101), 909);
        assert_eq!(walk_weight(1), 9);
        assert_eq!(walk_weight(2101), 18_909);
    }

    #[test]
    fn a_sample_that_keeps_no_candidate_never_walks() {
        for members in [0, 1, 1_000, 1_000_000_000] {
            for candidates in [1, 64, 10_000] {
                assert!(!walks(members, candidates, 0, 101), "{members} {candidates}");
            }
        }
    }

    /// Every candidate a match: 10 000 among 1 000 000 members walk, where
    /// 50 among 100 000 sort, the walk passing 2 000 members per match.
    #[test]
    fn a_sample_that_keeps_every_candidate_weighs_them_as_matches() {
        assert!(walks(1_000_000, 10_000, 64, 101));
        assert!(!walks(100_000, 50, 50, 101));
    }

    /// One stop's 1 078 candidates among 719 663 stop times, 69 of them in
    /// the hour, about 4 of a sample of 64: the walk would pass about 10 400
    /// stop times per match, so the candidates are sorted, 2.56e9 against
    /// 4.19e10, and they would be even if the whole sample passed, 4.09e10
    /// against 4.19e10.
    #[test]
    fn the_stop_window_sorts_its_candidates() {
        assert!(!walks(719_663, 1_078, 4, 101));
        assert!(!walks(719_663, 1_078, 64, 101));
    }

    /// One Vehicle in a hundred carries the rare tag and 63 of a sample of
    /// 64 pass a geo-query 99 of 100 Vehicles meet: among 20 000 Vehicles the
    /// 200 candidates walk, 1.39e9 against 1.16e9, and among 100 000 the
    /// 1 000 candidates walk, 3.47e10 against 5.82e9.
    #[test]
    fn the_rare_tag_pages_walk_their_candidates() {
        assert!(walks(20_000, 200, 63, 101));
        assert!(walks(100_000, 1_000, 63, 101));
    }

    /// Beside a geo-query 56 of 100 Vehicles meet, 36 of a sample of 64
    /// pass: among 20 000 Vehicles the 200 candidates sort, 7.92e8 against
    /// 1.16e9, and among 100 000 the 1 000 candidates walk, 1.98e10 against
    /// 5.82e9.
    #[test]
    fn a_rare_tag_beside_a_smaller_square_sorts_among_20_000_and_walks_among_100_000() {
        assert!(!walks(20_000, 200, 36, 101));
        assert!(walks(100_000, 1_000, 36, 101));
    }

    /// The deepest window a request can ask for weighs its walk within a
    /// `u64`, and the candidates' side of the verdict stays within a `bigint`
    /// for the bound's 10 001 rows and a whole sample kept.
    #[test]
    fn the_counts_cannot_overflow() {
        assert_eq!(walk_weight(u64::from(u32::MAX) * 2), u64::from(u32::MAX) * 18);
        assert!(i64::try_from(10_001 * 10_001 * SAMPLED_CANDIDATES * CANDIDATE_CENTIMICROS).is_ok());
    }
}
