//! The bounded continuation of a gated page's short walk.
//!
//! When the short walk's matches project the page full within the step's
//! dense walk but do not fill it, the page reads on over the stored walk past
//! the short walk's Evolutions, up to the dense walk, and is answered from
//! the walk once it holds what the page needs there. The continuation counts
//! the walk's matches among its first dense-walk Evolutions, stopping at the
//! page's need, so the walk visits the Evolutions after the short walk's only
//! when the short walk's count opens the continuation, and no further than
//! the page's last match.

use crate::stage1::{
    dense_walk::{BeyondShortWalk, DenseWalk},
    walk_visits::matches_among,
};
use andromeda_postgresql_query::one_time_gate::walk_matches::WalkMatches;
use sea_query::CommonTableExpression;

/// The continuation of a short walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DenseContinuation {
    /// How many Evolutions the short walk and the continuation visit
    /// together from where the page starts: the dense walk's.
    visits: u32,
    /// The fewest short-walk matches that open it.
    least: u64,
    /// How many matches the page needs from where the walks start.
    need: u64,
}

impl DenseContinuation {
    /// The continuation of a short walk visiting `short_walk` Evolutions for
    /// a page needing `need` matches, within `dense`; `None` when no number of
    /// the short walk's matches short of `need` projects the page full within
    /// it, when the short walk cannot find that many, or when the page needs
    /// more matches than the short walk visits and `dense` keeps no short
    /// walk for such a page.
    ///
    /// Matches found at the short walk's rate fill the page after `need *
    /// short_walk / matches` Evolutions, so the projection stays within the
    /// dense walk from `need * short_walk / dense.visits` matches on, rounded
    /// up.
    pub(super) fn of(dense: DenseWalk, short_walk: u32, need: u64) -> Option<DenseContinuation> {
        let walked = u64::from(short_walk);
        match dense.beyond_short_walk {
            BeyondShortWalk::Projected => {}
            BeyondShortWalk::Unprojected if need <= walked => {}
            BeyondShortWalk::Unprojected => return None,
        }
        if short_walk == 0 || dense.visits <= short_walk {
            return None;
        }
        let least = need.saturating_mul(walked).div_ceil(u64::from(dense.visits));
        (least < need && least <= walked).then_some(DenseContinuation {
            visits: dense.visits,
            least,
            need,
        })
    }

    /// The fewest short-walk matches that open the continuation: fewer, and
    /// the candidates decide the page.
    pub(super) const fn least(&self) -> u64 {
        self.least
    }

    /// `continued_walk_count`: how many of the stored walk's first
    /// dense-walk Evolutions match, counted up to the page's need, which the
    /// short walk's matches are among. It reaches the need exactly when the
    /// walks answer the page.
    ///
    /// Its gate reads it only once the short walk kept at least the least
    /// matches and fewer than the page needs, so the walk visits the
    /// Evolutions past the short walk's for no other page.
    pub(super) fn count(&self) -> CommonTableExpression {
        WalkMatches::Continued.counted_only(matches_among(self.visits, self.need))
    }
}

#[cfg(test)]
mod tests {
    use crate::stage1::{
        bucket_candidates::BUCKET_SHORT_WALK,
        dense_continuation::DenseContinuation,
        dense_walk::{BeyondShortWalk, DenseWalk},
        geometry_overlap::EXCLUSION_DENSE_WALK,
        scope_candidates::{SCOPE_DENSE_WALK, SCOPE_SHORT_WALK},
        window_candidates::{WINDOW_DENSE_WALK, WINDOW_SHORT_WALK},
    };
    use pretty_assertions::assert_eq;

    /// The least matches a continuation of `short_walk` within `dense` opens
    /// from for a page needing `need`, `None` when the page has none.
    fn least(dense: DenseWalk, short_walk: u32, need: u64) -> Option<u64> {
        DenseContinuation::of(dense, short_walk, need).map(|continuation| continuation.least)
    }

    /// A window step's dense walk, projecting beyond its short walk as an
    /// exclusion's does.
    const PROJECTED_WINDOW: DenseWalk = DenseWalk {
        visits: 1_500,
        beyond_short_walk: BeyondShortWalk::Projected,
    };

    /// The continuation counts the matches of the walk's first Evolutions
    /// up to the dense walk, the short walk's among them.
    #[test]
    fn the_continuation_counts_the_walk_up_to_the_dense_walk() {
        let exclusion = DenseContinuation::of(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 101).map(|continuation| continuation.visits);
        assert_eq!(exclusion, Some(400));
        let window = DenseContinuation::of(WINDOW_DENSE_WALK, WINDOW_SHORT_WALK, 21).map(|continuation| continuation.visits);
        assert_eq!(window, Some(1_500));
    }

    /// 21 matches among the first 200 Evolutions fill a page of 101 within
    /// 101 * 200 / 21 = 962 Evolutions, while 20 project it full only at
    /// 1 010, past the Scope's dense walk of 1 000.
    #[test]
    fn a_scope_page_of_101_continues_from_21_matches_within_1000_evolutions() {
        let continuation = DenseContinuation::of(SCOPE_DENSE_WALK, SCOPE_SHORT_WALK, 101);
        let expected = DenseContinuation {
            visits: 1_000,
            least: 21,
            need: 101,
        };
        assert_eq!(continuation, Some(expected));
    }

    /// 11 * 200 / 1 000 = 2.2, rounded up.
    #[test]
    fn a_scope_page_of_11_continues_from_3_matches() {
        let continuation = DenseContinuation::of(SCOPE_DENSE_WALK, SCOPE_SHORT_WALK, 11);
        let expected = DenseContinuation {
            visits: 1_000,
            least: 3,
            need: 11,
        };
        assert_eq!(continuation, Some(expected));
    }

    /// The Scope keeps no short walk for a page needing more matches than it
    /// visits Evolutions, so such a page lets its candidates decide.
    #[test]
    fn a_scope_page_of_201_has_no_continuation() {
        assert_eq!(DenseContinuation::of(SCOPE_DENSE_WALK, SCOPE_SHORT_WALK, 201), None);
    }

    #[test]
    fn a_scope_page_of_1001_has_no_continuation() {
        assert_eq!(DenseContinuation::of(SCOPE_DENSE_WALK, SCOPE_SHORT_WALK, 1_001), None);
    }

    /// 21 matches behind a 200-Evolution short walk fill within a
    /// 1,500-Evolution walk at the rate of 21 * 200 / 1,500 = 2.8 matches,
    /// so 3 project the page full.
    #[test]
    fn the_short_walk_projects_the_page_full_from_the_rounded_up_rate() {
        assert_eq!(least(WINDOW_DENSE_WALK, 200, 21), Some(3));
        assert_eq!(least(WINDOW_DENSE_WALK, 200, 51), Some(7));
    }

    #[test]
    fn no_continuation_follows_a_short_walk_visiting_no_evolution() {
        assert_eq!(least(PROJECTED_WINDOW, 0, 270), None);
        assert_eq!(least(EXCLUSION_DENSE_WALK, 0, 20), None);
    }

    /// A page of one is filled by its first match, so no fewer matches can
    /// project it full; a dense walk that ends within the short walk leaves
    /// nothing to continue over.
    #[test]
    fn a_projection_needing_the_whole_page_is_no_projection() {
        assert_eq!(least(WINDOW_DENSE_WALK, 200, 1), None);
        assert_eq!(least(EXCLUSION_DENSE_WALK, 50, 1), None);
        let short = DenseWalk {
            visits: 100,
            beyond_short_walk: BeyondShortWalk::Projected,
        };
        assert_eq!(least(short, 200, 20), None);
    }

    /// 13 matches among the first 50 Evolutions fill a page of 101 within
    /// 101 * 50 / 13 = 389 Evolutions, while 12 project it full only at 421,
    /// past the exclusion's dense walk of 400.
    #[test]
    fn a_page_of_101_over_a_short_walk_of_50_continues_from_13() {
        assert_eq!(least(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 101), Some(13));
    }

    /// A page of 5 010 behind a short walk of 50 projects full within 400
    /// Evolutions only from 627 matches, more than the walk can find.
    #[test]
    fn a_projection_past_what_the_short_walk_visits_is_no_projection() {
        assert_eq!(least(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 5_010), None);
    }

    /// A page of 400 behind a short walk of 50 projects full within 400
    /// Evolutions once all 50 match; a page of 401 would need 51.
    #[test]
    fn an_exclusion_continues_up_to_a_page_its_whole_short_walk_projects() {
        assert_eq!(least(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 400), Some(50));
        assert_eq!(least(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 401), None);
    }

    /// A page of 50 is one the short walk of 50 fills, and continues from 7
    /// matches (50 * 50 / 400, rounded up) when it does not.
    #[test]
    fn an_exclusion_page_the_short_walk_can_fill_continues_too() {
        assert_eq!(least(EXCLUSION_DENSE_WALK, BUCKET_SHORT_WALK, 50), Some(7));
    }

    /// A window page needing 200 is one its short walk can fill and continues
    /// from 27 matches (200 * 200 / 1,500, rounded up); a page needing 201
    /// holds no short walk, though the same rate would project it.
    #[test]
    fn a_window_continues_only_a_page_its_short_walk_can_fill() {
        assert_eq!(least(WINDOW_DENSE_WALK, WINDOW_SHORT_WALK, 200), Some(27));
        assert_eq!(least(WINDOW_DENSE_WALK, WINDOW_SHORT_WALK, 201), None);
        assert_eq!(least(PROJECTED_WINDOW, WINDOW_SHORT_WALK, 201), Some(27));
    }
}
