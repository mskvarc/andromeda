//! The box test a temporal geo query's candidate read applies to a stored
//! box, rendered once for each way a statement may read the reference
//! geometry.
//!
//! The page and the count of one step read the same candidates but are planned
//! differently: the page once without its values, so it reads the reference
//! once per execution, and the count with them, so it spells the reference
//! into the test. Each takes the rendering of its own statement's reading.
//!
//! The test also records whether it keeps the boxes inside a cover of the
//! reference or every box outside an exclusion around it, since the two cost
//! the read differently: a cover yields close to the Evolutions the relation
//! keeps, an exclusion every Evolution outside the box at the cost of every
//! row it holds there.

use crate::stage1::dense_walk::{BeyondShortWalk, DenseWalk};
use andromeda_ngsi_ld_geometry::reach_region::ReachRegion;
use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
use andromeda_postgresql_query::{
    geo_reference::{GeoReference, ReferenceReading},
    stored_geometry::{BoxIndexing, GeometryBox, box_test},
};
use sea_query::SimpleExpr;

/// The dense walk of an exclusion's candidates: at most 400 Evolutions walked
/// in their place, when the short walk's matches project the page full within
/// them.
///
/// An exclusion's strips meet nearly every bucket row of a fleet that stays
/// outside the box, so the read costs every such row where the walk stops at
/// the page's last match. Over an hour's window of a fleet of about 1 500
/// vehicles the strips and the candidates they name cost 10 800 to 13 600
/// buffer hits before the narrowed walk starts, where the walk costs about 10
/// an Evolution over uncompressed history and about 18 over a compressed
/// chunk, so 400 Evolutions walked in vain cost less than the strips. A page
/// of 101 behind a short walk of 50 continues over the next 350 Evolutions
/// from 13 matches, a quarter of the Evolutions it visited. Hours in which 13
/// to 30 of the first 50 vehicles move fill such a page within 330 Evolutions
/// for about 3 000 buffer hits, where a dense walk of 200 leaves them to the
/// strips at about 21 000. The strips cost the same however deep the page
/// starts, so a page the short walk cannot fill keeps it for the projection.
pub(super) const EXCLUSION_DENSE_WALK: DenseWalk = DenseWalk {
    visits: 400,
    beyond_short_walk: BeyondShortWalk::Projected,
};

/// Which boxes a box test keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverlapReach {
    /// The boxes meeting a cover of the reference: the area relations and
    /// `near` with a `maxDistance`.
    Cover,
    /// The boxes not strictly inside a box around the reference: `disjoint`
    /// against a reference with an inside and `near` with a `minDistance`
    /// alone.
    Exclusion,
}

impl OverlapReach {
    /// The dense walk of a read keeping these boxes, `None` when the
    /// candidates are read whenever the short walk falls short.
    pub(super) const fn dense_walk(self) -> Option<DenseWalk> {
        match self {
            OverlapReach::Cover => None,
            OverlapReach::Exclusion => Some(EXCLUSION_DENSE_WALK),
        }
    }
}

/// A box test over a stored box, as each reading of the reference renders it.
#[derive(Debug, Clone)]
pub(super) struct GeometryOverlap {
    /// The test with the reference spelled into it.
    inline: SimpleExpr,
    /// The test with the reference read once per execution.
    once: SimpleExpr,
    /// Which boxes the test keeps.
    reach: OverlapReach,
}

impl GeometryOverlap {
    /// The index-served test of `subject` against the box `geo`'s relation
    /// admits, `None` for a relation that admits no box.
    pub(super) fn of(geo: &CompiledGeoQuery, subject: &GeometryBox) -> Option<GeometryOverlap> {
        let reach = match ReachRegion::of(&geo.georel, &geo.geometry().planar()) {
            ReachRegion::Whole => return None,
            ReachRegion::Cover(_) => OverlapReach::Cover,
            ReachRegion::Outside(_) => OverlapReach::Exclusion,
        };
        let render = |reading| box_test(&geo.georel, &GeoReference::new(geo.geometry(), reading), subject, BoxIndexing::Indexed);
        render(ReferenceReading::Inline)
            .zip(render(ReferenceReading::Once))
            .map(|(inline, once)| GeometryOverlap { inline, once, reach })
    }

    /// The test as a statement that reads the reference as `reading` says
    /// spells it.
    pub(super) const fn read(&self, reading: ReferenceReading) -> &SimpleExpr {
        match reading {
            ReferenceReading::Inline => &self.inline,
            ReferenceReading::Once => &self.once,
        }
    }

    /// Which boxes the test keeps.
    pub(super) const fn reach(&self) -> OverlapReach {
        self.reach
    }
}
