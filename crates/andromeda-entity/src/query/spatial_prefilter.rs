//! Narrowing a geo-query's default `location` instances through the in-memory
//! spatial index, to the candidates a page reads in identifier order.
//!
//! A page needs `need` matches from where it starts: its offset and its rows,
//! one past the page included, or its rows past a cursor. The index names the
//! first `chunk` candidates from there, `chunk` being four times the need,
//! held to at least [`OrderedCandidates::LOOKED_UP`] and at most 2 000, and
//! whether more follow. Four times covers a relation that keeps a quarter of
//! its box hits, about a `near` circle in its box at 76 % or a block at 82 %.
//! The store judges candidates at the same cost from twice to eight times the
//! need, and binds an identifier in about 0.16 µs, 0.07 ms for the 404 of a
//! page of 100 and 0.31 ms at 2 000. A page needing more than 1 000 matches
//! would hold less than twice its need, so the index leaves it to the store.
//!
//! The index also leaves a page to the store when its candidates lie dense in
//! identifier order: a filled chunk in which at least two in three of the
//! entries the index walked are candidates ([`CandidateDensity::Dense`]). The
//! store's own geo page walks the Entities of the selected types in
//! identifier order and stops once the page is full, paying one ordered read
//! for each Entity it passes. A named candidate costs it about 3/2 of that
//! (1.4 to 1.8 times in buffer hits per match), being bound, sorted and
//! looked up by identifier. Naming pays only while the walk would pass more
//! than 3/2 Entities for each candidate, so at two in three the walk is the
//! cheaper read. The index measures the ratio on its own walk of the same
//! order, at no extra cost; an answer it read from the R-tree's hits or
//! among named Entities is sparse, and a union of types is dense only when
//! every type's answer is.

use crate::query::EntityQueryService;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, identifier_spelling::IdentifierSpelling};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    geo::{
        compiled_geo_query::CompiledGeoQuery,
        default_location_narrowing::{DefaultLocationNarrowing, OrderedCandidates},
    },
    name_stage::Expanded,
    page_window::{PageStart, PageWindow},
};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_spatial_index::{
    entity::{
        index::{Admitted, SpatialEntityIndex},
        ordered_read::{CandidateChunk, CandidateDensity, OrderedAnswer, OrderedFrom},
    },
    key::{SpatialKey, flatten_or_type_iris},
};
use iri_rs::IriBuf;
use std::{collections::HashSet, sync::Arc};

/// The most matches a page may need for the index to name its candidates.
const NEED_AT_MOST: u64 = 1_000;

/// How many candidates a chunk holds for each match the page needs.
const CANDIDATES_PER_MATCH: u64 = 4;

/// The most candidates a chunk holds.
const CHUNK_AT_MOST: u64 = 2_000;

/// The part of a query the index can answer: one geo filter over an
/// enumerable set of entity types.
struct Accelerable<'a> {
    /// The query's geo filter.
    geo: &'a CompiledGeoQuery,
    /// The query's one entity selector.
    selector: &'a EntityConstraint<Expanded>,
    /// The expanded types the selector reaches.
    type_iris: Vec<IriBuf>,
}

/// Whether the index can answer a query at all, before any index is consulted.
///
/// The index holds the default instance of `location` alone, keyed by a single
/// `(type, geoproperty)` pair, so it accelerates a `location` geo-query with
/// exactly one selector whose type selection is a type or a union of types. A
/// query on any other `GeoProperty`, a union of selectors (clause 5.2.33), a
/// conjunctive type selection or an untyped selector is handed to the store to
/// evaluate in full.
fn accelerable(compiled: &CompiledEntityQuery) -> Option<Accelerable<'_>> {
    let geo = compiled.selection.geo.as_ref().filter(|geo| geo.geoproperty.as_str() == LOCATION.as_str())?;
    let [selector] = compiled.selection.selectors.as_slice() else {
        return None;
    };
    let type_iris = flatten_or_type_iris(selector.type_selection.as_ref()?)?;
    Some(Accelerable { geo, selector, type_iris })
}

impl Accelerable<'_> {
    /// The Entities the query's selector names, each by the spelling the
    /// index tells it apart by: none when it names none.
    fn requested(&self) -> HashSet<IdentifierSpelling> {
        self.selector.ids.iter().map(IdentifierSpelling::from).collect()
    }
}

/// The `size` candidates a read of the index past where a page starting at
/// `start` starts asks for, among `requested` when it names any.
fn candidate_chunk<'c>(requested: &'c HashSet<IdentifierSpelling>, start: &'c PageStart, size: usize) -> CandidateChunk<'c> {
    CandidateChunk {
        admitted: if requested.is_empty() { Admitted::Every } else { Admitted::Among(requested) },
        from: OrderedFrom::of(start),
        size,
    }
}

/// `compiled` narrowed to the candidates `answer` names from where a page
/// starting at `start` starts, or `None` when one of them names no
/// identifier.
fn narrowed_by(compiled: &CompiledEntityQuery, accelerable: &Accelerable<'_>, answer: &OrderedAnswer, start: &PageStart) -> Option<Arc<CompiledEntityQuery>> {
    let ids = identified(&answer.ids)?;
    tracing::debug!(
        "spatial prefilter hit: {} default-location candidate(s), {:?}, for geoQ={:?}",
        ids.len(),
        answer.extent,
        accelerable.geo.georel
    );
    let mut narrowed = compiled.clone(); // clone: the cached query is shared and must not be mutated in place
    narrowed.selection.default_location = DefaultLocationNarrowing::Candidates(OrderedCandidates::new(ids, start, answer.extent));
    Some(Arc::new(narrowed))
}

/// How many candidates the index names for a page over `window`, `None` when
/// the page needs more than [`NEED_AT_MOST`] matches.
pub(crate) fn chunk_size(window: &PageWindow) -> Option<usize> {
    let need = window.need();
    if need > NEED_AT_MOST {
        return None;
    }
    let floor = u64::try_from(OrderedCandidates::LOOKED_UP).ok()?;
    usize::try_from(need.saturating_mul(CANDIDATES_PER_MATCH).clamp(floor, CHUNK_AT_MOST)).ok()
}

/// The identifiers the index's candidates spell, in their order, or `None`
/// when one spelling does not parse back into an identifier.
///
/// Every spelling the index holds was made from an identifier, so a failure
/// breaks that invariant. The query is then left to the store in full, which
/// can only cost time, rather than narrowed without the entity.
fn identified(candidates: &[IdentifierSpelling]) -> Option<Vec<Identifier>> {
    candidates
        .iter()
        .map(|spelling| {
            Identifier::try_from(spelling)
                .inspect_err(|error| tracing::error!(%spelling, %error, "the spatial index holds a spelling that names no identifier"))
                .ok()
        })
        .collect()
}

impl EntityQueryService {
    /// Consult the spatial index for the entities whose default `location`
    /// instance can satisfy the geo-query, from where `window` starts, and
    /// hand them to the store as a [`DefaultLocationNarrowing`].
    ///
    /// Clause 5.7.2.4 lets any instance of `location` match, and the index holds
    /// one per entity: the default instance, exactly as the store hoists it. Its
    /// answer therefore narrows the default-instance half of the relation only;
    /// the store evaluates every instance carrying a `datasetId` itself, so an
    /// entity whose only matching instance has one is never narrowed away,
    /// whatever the index holds. The index narrows only where it holds every
    /// entity's default instance, what [`SpatialAcceleration`] guarantees for
    /// the configured consistency mode, and what an unseeded scope declines to
    /// claim. A candidate that no longer matches is harmless: the store
    /// re-applies the clause 4.10 relation to every one.
    ///
    /// Returns the query unchanged when it is not geo-accelerable, when no index
    /// may narrow it, when the index declines the relation, a `disjoint` whose
    /// reference has no inside to exclude, which no box bounds, when the page
    /// needs more than [`NEED_AT_MOST`] matches, when the candidates lie
    /// dense, so the store's walk fills the page cheaper than it reads them
    /// named, or for a Snapshot branch, which the live index does not
    /// describe; the store then evaluates every instance in full. A request that names its entities is answered by no
    /// other, so the index names and counts only those.
    ///
    /// [`SpatialAcceleration`]: crate::spatial_acceleration::SpatialAcceleration
    pub(crate) async fn spatial_prefilter(&self, target: &ContextTarget, compiled: &Arc<CompiledEntityQuery>, window: &PageWindow) -> Arc<CompiledEntityQuery> {
        if target.snapshot().is_some() {
            return Arc::clone(compiled);
        }
        let Some(accelerable) = accelerable(compiled) else {
            return Arc::clone(compiled);
        };
        let Some(size) = chunk_size(window) else {
            return Arc::clone(compiled);
        };
        let requested = accelerable.requested();
        let chunk = candidate_chunk(&requested, &window.start, size);
        let Some(Some(answer)) = self.spatial.narrow(|index| self.candidates(index, &accelerable, chunk)).await else {
            return Arc::clone(compiled);
        };
        match answer.density {
            CandidateDensity::Dense => {
                tracing::debug!("spatial prefilter left dense candidates to the store for geoQ={:?}", accelerable.geo.georel);
                Arc::clone(compiled)
            }
            CandidateDensity::Sparse => narrowed_by(compiled, &accelerable, &answer, &window.start).unwrap_or_else(|| Arc::clone(compiled)),
        }
    }

    /// `compiled` narrowed to the `size` candidates the index names past where
    /// a page starting at `start` starts, to continue a page cut from a prefix
    /// of the candidates past its last one, or `None` when the index declines
    /// the query.
    ///
    /// The index is read without a catch-up
    /// ([`SpatialAcceleration::continue_narrowing`]): the query was narrowed
    /// through it once already.
    ///
    /// [`SpatialAcceleration::continue_narrowing`]: crate::spatial_acceleration::SpatialAcceleration::continue_narrowing
    pub(crate) fn continued_prefilter(&self, compiled: &Arc<CompiledEntityQuery>, start: &PageStart, size: usize) -> Option<Arc<CompiledEntityQuery>> {
        let accelerable = accelerable(compiled)?;
        let requested = accelerable.requested();
        let chunk = candidate_chunk(&requested, start, size);
        let answer = self.spatial.continue_narrowing(|index| self.candidates(index, &accelerable, chunk))??;
        narrowed_by(compiled, &accelerable, &answer, start)
    }

    /// The candidates `chunk` asks for among every type partition's, merged
    /// in its order with each entity once, or `None` when any one partition
    /// declines to answer.
    fn candidates(&self, index: &SpatialEntityIndex, accelerable: &Accelerable<'_>, chunk: CandidateChunk<'_>) -> Option<OrderedAnswer> {
        let answers = accelerable
            .type_iris
            .iter()
            .map(|type_iri| {
                let key = SpatialKey::new(self.tenant.clone(), type_iri.clone(), AttributeName::from(accelerable.geo.geoproperty.clone()));
                // A partition that declines for any one type would otherwise
                // contribute no candidate, which is indistinguishable from
                // that type having no default instance in range. The store
                // then evaluates every instance in full.
                index.ordered(&key, &accelerable.geo.georel, accelerable.geo.geometry().form(), chunk)
            })
            .collect::<Option<Vec<OrderedAnswer>>>()?;
        Some(OrderedAnswer::merged(answers, chunk.from.read_order(), chunk.size))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        query::{service_test_double::service_narrowing_through, spatial_prefilter::chunk_size},
        spatial_acceleration::SpatialAcceleration,
    };
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_geometry::{
        form::{GeometryForm, PolygonRings},
        geo_rel::GeoRel,
        geometry::Geometry,
        linear_ring::LinearRing,
        position::Position,
        positive_distance::PositiveDistance,
    };
    use andromeda_ngsi_ld_lexicon::{entity_type_iri::EntityTypeIri, identifier::Identifier, identifier_spelling::IdentifierSpelling};
    use andromeda_ngsi_ld_query::{
        cursor::PageCursor,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        geo::{
            compiled_geo_query::CompiledGeoQuery,
            default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing, OrderedCandidates},
        },
        page_window::{PageStart, PageWindow},
        read_order::ReadOrder,
        type_selection::TypeSelection,
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
    use andromeda_spatial_index::{
        entity::{entry::SpatialEntry, index::SpatialEntityIndex},
        key::SpatialKey,
    };
    use andromeda_tenancy::tenant_ref::TenantRef;
    use iri_rs::IriBuf;
    use pretty_assertions::assert_eq;
    use std::{collections::HashMap, str::FromStr, sync::Arc};

    const VEHICLE: &str = "https://example.org/Vehicle";
    const BUILDING: &str = "https://example.org/Building";

    /// The types of an Entity that is a Vehicle alone.
    const A_VEHICLE: &[&str] = &[VEHICLE];

    /// The types of an Entity that is a Building alone.
    const A_BUILDING: &[&str] = &[BUILDING];

    /// The types of an Entity that is both.
    const BOTH: &[&str] = &[VEHICLE, BUILDING];

    fn uri(raw: &str) -> Identifier {
        raw.parse().expect("a well-formed URI")
    }

    fn point(longitude: f64) -> Geometry {
        Geometry::new(GeometryForm::Point(
            Position::try_new(longitude, 0.0, None).expect("a test position lies on the CRS84 axes"),
        ))
    }

    fn key(type_iri: &str) -> SpatialKey {
        SpatialKey::new(
            TenantRef::UnnamedDefault,
            IriBuf::new(type_iri.to_owned()).expect("a well-formed IRI"),
            LOCATION.as_str().parse().expect("valid attribute name"),
        )
    }

    /// An index whose `location` scope a rebuild seeded with `placed`: each
    /// entity at a longitude on the equator, in the partition of each of its
    /// types.
    fn seeded(placed: &[(&str, f64, &[&str])]) -> Arc<SpatialEntityIndex> {
        let index = Arc::new(SpatialEntityIndex::new());
        let mut entries: HashMap<SpatialKey, Vec<SpatialEntry>> = HashMap::new();
        for (id, longitude, types) in placed {
            for type_iri in *types {
                let spelling = IdentifierSpelling::from(&uri(id));
                entries
                    .entry(key(type_iri))
                    .or_default()
                    .extend(SpatialEntry::new(spelling, point(*longitude).form()));
            }
        }
        index.rebuild(
            &TenantRef::UnnamedDefault,
            &LOCATION.as_str().parse().expect("valid attribute name"),
            entries,
            index.current_generation(),
        );
        index
    }

    /// Entities of one of `types` whose `location` stands in `georel` to
    /// `reference`.
    fn located_of(types: &[&str], georel: GeoRel, reference: Geometry) -> Arc<CompiledEntityQuery> {
        let alternatives = types.iter().map(|raw| vec![raw.parse::<EntityTypeIri>().expect("a well-formed IRI")]).collect();
        let selection = EntitySelection {
            selectors: vec![EntityConstraint {
                ids: Vec::new(),
                id_pattern: None,
                type_selection: TypeSelection::of_alternatives(alternatives),
            }],
            geo: Some(CompiledGeoQuery::new(georel, reference, LOCATION.as_str().parse().expect("an absolute IRI"))),
            ..EntitySelection::default()
        };
        Arc::new(CompiledEntityQuery::builder().selection(selection).build())
    }

    /// Entities of one of `types` within 1 km of the origin.
    fn near_origin_of(types: &[&str]) -> Arc<CompiledEntityQuery> {
        let near = GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str("1000").expect("a positive distance")),
            min_distance: None,
        };
        located_of(types, near, point(0.0))
    }

    /// Entities of one of `types` disjoint from the square of side 2° around
    /// the origin.
    fn disjoint_from_origin_of(types: &[&str]) -> Arc<CompiledEntityQuery> {
        let ring = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0)]
            .into_iter()
            .map(|(longitude, latitude)| Position::try_new(longitude, latitude, None).expect("a test position lies on the CRS84 axes"))
            .collect();
        let square = PolygonRings::new(vec![LinearRing::try_new(ring).expect("a test square is closed")]);
        located_of(types, GeoRel::Disjoint, Geometry::new(GeometryForm::Polygon(square)))
    }

    /// `count` Vehicles spelled by their rank, on the equator at the
    /// longitude `placed` gives each rank.
    fn vehicles(count: u32, placed: impl Fn(u32) -> f64) -> Arc<SpatialEntityIndex> {
        let ids: Vec<(String, f64)> = (0..count).map(|rank| (format!("urn:ngsi-ld:Thing:{rank:03}"), placed(rank))).collect();
        let placed: Vec<(&str, f64, &[&str])> = ids.iter().map(|(id, longitude)| (id.as_str(), *longitude, A_VEHICLE)).collect();
        seeded(&placed)
    }

    async fn narrowing(
        index: Arc<SpatialEntityIndex>,
        target: &ContextTarget,
        query: &Arc<CompiledEntityQuery>,
        window: &PageWindow,
    ) -> DefaultLocationNarrowing {
        let service = service_narrowing_through(SpatialAcceleration::CommitSynchronous(index));
        service.spatial_prefilter(target, query, window).await.selection.default_location.clone()
    }

    /// The first page of 100, read with the row past it.
    fn first_page() -> PageWindow {
        PageWindow::offset(101, 0)
    }

    #[tokio::test]
    async fn a_union_of_types_merges_their_ordered_candidates_once_each() {
        let index = seeded(&[
            ("urn:ngsi-ld:Thing:c", 0.001, A_VEHICLE),
            ("urn:ngsi-ld:Thing:b", 0.002, BOTH),
            ("urn:ngsi-ld:Thing:a", 0.003, A_BUILDING),
            ("urn:ngsi-ld:Thing:far", 50.0, A_BUILDING),
        ]);
        let narrowed = narrowing(index, &ContextTarget::Live, &near_origin_of(BOTH), &first_page()).await;
        assert_eq!(
            narrowed,
            DefaultLocationNarrowing::Candidates(OrderedCandidates::new(
                vec![uri("urn:ngsi-ld:Thing:a"), uri("urn:ngsi-ld:Thing:b"), uri("urn:ngsi-ld:Thing:c")],
                &first_page().start,
                CandidateExtent::Complete,
            ))
        );
    }

    #[tokio::test]
    async fn a_backward_cursor_page_names_its_candidates_descending_before_the_cursor() {
        let index = seeded(&[
            ("urn:ngsi-ld:Thing:a", 0.001, A_VEHICLE),
            ("urn:ngsi-ld:Thing:b", 0.002, A_VEHICLE),
            ("urn:ngsi-ld:Thing:c", 0.003, A_VEHICLE),
        ]);
        let window = PageWindow {
            limit: 2,
            start: PageStart::Cursor(Some(PageCursor::Before(uri("urn:ngsi-ld:Thing:c")))),
        };
        let narrowed = narrowing(index, &ContextTarget::Live, &near_origin_of(A_VEHICLE), &window).await;
        let expected = OrderedCandidates::new(
            vec![uri("urn:ngsi-ld:Thing:b"), uri("urn:ngsi-ld:Thing:a")],
            &window.start,
            CandidateExtent::Complete,
        );
        assert_eq!(expected.order(), ReadOrder::Descending);
        assert_eq!(expected.looked_up(), None, "candidates past a cursor narrow no reader but the page");
        assert_eq!(narrowed, DefaultLocationNarrowing::Candidates(expected));
    }

    /// The 500 hits pass the 113 the sparse read sorts for a chunk of 404, so
    /// the index walks, and every entry it walks is a candidate.
    #[tokio::test]
    async fn a_dense_disjoint_answer_leaves_the_query_to_the_store() {
        let index = vehicles(500, |rank| 2.0 + f64::from(rank) * 0.01);
        let narrowed = narrowing(index, &ContextTarget::Live, &disjoint_from_origin_of(A_VEHICLE), &first_page()).await;
        assert_eq!(narrowed, DefaultLocationNarrowing::Unnarrowed);
    }

    #[tokio::test]
    async fn a_sparse_disjoint_answer_narrows() {
        let index = vehicles(100, |rank| if rank == 42 { 50.0 } else { -0.5 + f64::from(rank) * 0.01 });
        let narrowed = narrowing(index, &ContextTarget::Live, &disjoint_from_origin_of(A_VEHICLE), &first_page()).await;
        assert_eq!(
            narrowed,
            DefaultLocationNarrowing::Candidates(OrderedCandidates::new(
                vec![uri("urn:ngsi-ld:Thing:042")],
                &first_page().start,
                CandidateExtent::Complete,
            ))
        );
    }

    #[test]
    fn a_page_of_100_reads_a_chunk_of_404_and_a_small_page_at_least_64() {
        assert_eq!(chunk_size(&first_page()), Some(404));
        assert_eq!(chunk_size(&PageWindow::offset(11, 0)), Some(64));
        assert_eq!(chunk_size(&PageWindow::offset(101, 400)), Some(2_000));
    }

    #[tokio::test]
    async fn a_page_needing_more_than_a_thousand_rows_is_left_to_the_store() {
        assert_eq!(chunk_size(&PageWindow::offset(101, 899)), Some(2_000));
        assert_eq!(chunk_size(&PageWindow::offset(101, 900)), None);
        let index = seeded(&[("urn:ngsi-ld:Thing:a", 0.001, A_VEHICLE)]);
        let narrowed = narrowing(index, &ContextTarget::Live, &near_origin_of(A_VEHICLE), &PageWindow::offset(101, 900)).await;
        assert_eq!(narrowed, DefaultLocationNarrowing::Unnarrowed);
    }

    #[tokio::test]
    async fn a_snapshot_branch_is_not_narrowed() {
        let index = seeded(&[("urn:ngsi-ld:Thing:a", 0.001, A_VEHICLE)]);
        let key = SnapshotKey::try_from(7).expect("a positive key");
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(key, uri("urn:ngsi-ld:Snapshot:1")));
        let narrowed = narrowing(index, &snapshot, &near_origin_of(A_VEHICLE), &first_page()).await;
        assert_eq!(narrowed, DefaultLocationNarrowing::Unnarrowed);
    }
}
