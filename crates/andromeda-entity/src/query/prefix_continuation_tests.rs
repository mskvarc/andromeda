//! A page the store cut from a prefix of the spatial index's candidates,
//! continued from the index past the prefix's last candidate.
//!
//! A thousand Vehicles stand at one point, so the index names every one of
//! them as a candidate, and the store double matches every hundredth, or the
//! share a test names, among the candidates it is handed, reading through the
//! last of a prefix and no further, as the store's indexed geo page does. The
//! index also holds a Vehicle far away after each of them in identifier order,
//! so one in two of the entries it walks is a candidate and it narrows the
//! page rather than leave dense candidates to the store.
//!
//! A page read whole goes to the store in one call, which answers one its
//! prefix leaves short by its heads alone: they say where the page continues
//! before any row is read.

use crate::{
    error::EntityError,
    port::{
        linked_target::{ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads, StoredRow},
        query::{EntityQueryStore, PageOutcome, PageRead},
        retrieved_entity::RetrievedEntity,
        stored_entry::StoredEntry,
    },
    query::service_test_double::service_querying_through,
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_geometry::{form::GeometryForm, geo_rel::GeoRel, geometry::Geometry, position::Position, positive_distance::PositiveDistance};
use andromeda_ngsi_ld_lexicon::{entity_type_iri::EntityTypeIri, identifier::Identifier, identifier_spelling::IdentifierSpelling};
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    cursor::PageCursor,
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    geo::{
        compiled_geo_query::CompiledGeoQuery,
        default_location_narrowing::{CandidateExtent, DefaultLocationNarrowing},
        read_through::ReadThrough,
    },
    page_window::{PageStart, PageWindow},
    projection::instance_system_times::InstanceSystemTimes,
    read_order::ReadOrder,
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_spatial_index::{
    entity::{entry::SpatialEntry, index::SpatialEntityIndex},
    key::SpatialKey,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use futures::{StreamExt, TryStreamExt, stream};
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    str::FromStr,
    sync::{Arc, Mutex},
};

const VEHICLE: &str = "https://example.org/Vehicle";

/// The number of matches among every Vehicle, which a counted page reports.
const MATCHES: i64 = 10;

/// What one read of the store double was asked for.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    /// The page window.
    window: PageWindow,
    /// How many candidates the index named and whether they are every one,
    /// `None` for a read the index did not narrow.
    candidates: Option<(usize, CandidateExtent)>,
    /// Whether the read counts its matches.
    count: CountPolicy,
}

/// What one read of the rows of a page's heads was asked for.
#[derive(Debug, Clone, PartialEq)]
struct RowsAsked {
    /// The Entities whose rows were read, in order.
    heads: Vec<Identifier>,
    /// Whether the read takes the instances' own system times.
    instance_times: InstanceSystemTimes,
}

/// A store holding `vehicles` Vehicles, `v0000` onwards, each read matching
/// when its number is a multiple of `nth`.
struct EveryNth {
    /// The Vehicles held.
    vehicles: u32,
    /// The step between the numbers of two matches.
    nth: u32,
    /// The head reads asked for, in order.
    asked: Mutex<Vec<Asked>>,
    /// The row reads asked for, in order.
    rows_asked: Mutex<Vec<RowsAsked>>,
    /// The pages read whole, heads and rows together, in order.
    pages_asked: Mutex<Vec<Asked>>,
}

fn vehicle(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:v{number:04}").parse().expect("a well-formed URI")
}

fn number_of(id: &Identifier) -> u32 {
    id.as_str().rsplit('v').next().and_then(|digits| digits.parse().ok()).expect("a Vehicle number")
}

fn row(id: &Identifier) -> StoredEntry<RetrievedEntity> {
    let document = sonic_rs::json!([{ "@id": id.as_str(), "@type": [VEHICLE] }]);
    let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state");
    let at = "2026-12-01T00:00:00Z".parse().expect("an RFC 3339 instant");
    StoredEntry::Read(RetrievedEntity {
        state: Arc::new(state),
        sys_attrs: SysAttrsSnapshot {
            created_at: at,
            modified_at: at,
            expires_at: None,
        },
    })
}

impl EveryNth {
    /// A store of `vehicles` Vehicles, every `nth` a match, asked for nothing
    /// yet.
    fn holding(vehicles: u32, nth: u32) -> Arc<EveryNth> {
        Arc::new(EveryNth {
            vehicles,
            nth,
            asked: Mutex::new(Vec::new()),
            rows_asked: Mutex::new(Vec::new()),
            pages_asked: Mutex::new(Vec::new()),
        })
    }

    /// The identifiers a read in `order` past where `start` starts visits,
    /// and whether they reach every match.
    fn visited(&self, compiled: &CompiledEntityQuery, start: &PageStart) -> (Vec<Identifier>, ReadThrough) {
        match &compiled.selection.default_location {
            DefaultLocationNarrowing::Candidates(candidates) => {
                let reach = match candidates.extent() {
                    CandidateExtent::Complete => ReadThrough::EveryMatch,
                    CandidateExtent::Prefix => ReadThrough::LastCandidate,
                };
                (candidates.ids().to_vec(), reach)
            }
            DefaultLocationNarrowing::Unnarrowed => {
                let mut every: Vec<Identifier> = (0..self.vehicles).map(vehicle).collect();
                match start {
                    PageStart::Cursor(Some(PageCursor::After(boundary))) => every.retain(|id| id.as_str() > boundary.as_str()),
                    PageStart::Cursor(Some(PageCursor::Before(boundary))) => every.retain(|id| id.as_str() < boundary.as_str()),
                    PageStart::Offset(_) | PageStart::Cursor(None | Some(PageCursor::End)) => {}
                }
                if start.read_order() == ReadOrder::Descending {
                    every.reverse();
                }
                (every, ReadThrough::EveryMatch)
            }
        }
    }

    /// The heads a read of `compiled` over `window` counted as `count` asks
    /// takes.
    fn heads(&self, compiled: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> PageHeads {
        let (visited, read_through) = self.visited(compiled, &window.start);
        let skipped = match window.start {
            PageStart::Offset(offset) => usize::try_from(offset).expect("a test offset"),
            PageStart::Cursor(_) => 0,
        };
        let mut heads: Vec<PageHead> = visited
            .iter()
            .filter(|id| number_of(id).is_multiple_of(self.nth))
            .skip(skipped)
            .take(usize::try_from(window.limit).expect("a test limit"))
            .map(|id| PageHead {
                id: id.clone(),
                row: StoredRow::new(i64::from(number_of(id))),
            })
            .collect();
        if window.start.read_order() == ReadOrder::Descending {
            heads.reverse();
        }
        PageHeads {
            heads,
            total_count: match count {
                CountPolicy::Emit => Some(MATCHES),
                CountPolicy::Omit => None,
            },
            read_through,
        }
    }
}

/// What a read of `compiled` over `window` counted as `count` asks was asked
/// for.
fn asked(compiled: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Asked {
    let candidates = match &compiled.selection.default_location {
        DefaultLocationNarrowing::Candidates(candidates) => Some((candidates.ids().len(), candidates.extent())),
        DefaultLocationNarrowing::Unnarrowed => None,
    };
    Asked {
        window: window.clone(),
        candidates,
        count,
    }
}

/// The Entities of `heads`, in order.
fn entries_of(heads: &[PageHead]) -> EntryStream {
    let entries: Vec<_> = heads.iter().map(|head| Ok(row(&head.id))).collect();
    stream::iter(entries).boxed()
}

#[async_trait]
impl EntityQueryStore for EveryNth {
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        self.asked.lock().expect("an unpoisoned record").push(asked(compiled, window, count));
        Ok(self.heads(compiled, window, count))
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        heads: &[PageHead],
        instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        self.rows_asked.lock().expect("an unpoisoned record").push(RowsAsked {
            heads: heads.iter().map(|head| head.id.clone()).collect(),
            instance_times,
        });
        Ok(entries_of(heads))
    }

    async fn query_page(
        &self,
        _target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        _instance_times: InstanceSystemTimes,
    ) -> Result<PageOutcome, EntityError> {
        self.pages_asked.lock().expect("an unpoisoned record").push(asked(compiled, window, count));
        let read_window = window.with_lookahead();
        let page = self.heads(compiled, &read_window, count);
        let heads_read = u32::try_from(page.heads.len()).expect("a test page");
        if page.read_through.leaves_short(heads_read, &read_window) {
            return Ok(PageOutcome::Short(page));
        }
        let (kept, _) = window.settle(page.heads);
        Ok(PageOutcome::Settled(PageRead {
            heads_read,
            total_count: page.total_count,
            entries: entries_of(&kept),
        }))
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        panic!("a page reads the store's states, never its identifiers alone")
    }

    async fn linked_targets(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, EntityError> {
        panic!("a page follows no Relationship")
    }
}

/// The Vehicle the index holds far away right after `vehicle(number)` in
/// identifier order.
fn far_vehicle(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:v{number:04}-far").parse().expect("a well-formed URI")
}

fn on_the_equator(longitude: f64) -> Geometry {
    Geometry::new(GeometryForm::Point(
        Position::try_new(longitude, 0.0, None).expect("a test position lies on the CRS84 axes"),
    ))
}

fn origin() -> Geometry {
    on_the_equator(0.0)
}

/// An index seeded with `vehicles` Vehicles at the origin, each followed by
/// one 10° east.
fn seeded(vehicles: u32) -> Arc<SpatialEntityIndex> {
    let index = Arc::new(SpatialEntityIndex::new());
    let key = SpatialKey::new(
        TenantRef::UnnamedDefault,
        IriBuf::new(VEHICLE.to_owned()).expect("a well-formed IRI"),
        LOCATION.as_str().parse().expect("valid attribute name"),
    );
    let entries = (0..vehicles)
        .flat_map(|number| {
            [
                SpatialEntry::new(IdentifierSpelling::from(&vehicle(number)), origin().form()),
                SpatialEntry::new(IdentifierSpelling::from(&far_vehicle(number)), on_the_equator(10.0).form()),
            ]
        })
        .flatten()
        .collect();
    index.rebuild(
        &TenantRef::UnnamedDefault,
        &LOCATION.as_str().parse().expect("valid attribute name"),
        HashMap::from([(key, entries)]),
        index.current_generation(),
    );
    index
}

/// Vehicles within 1 km of the origin.
fn near_origin() -> Arc<CompiledEntityQuery> {
    let selection = EntitySelection {
        selectors: vec![EntityConstraint {
            ids: Vec::new(),
            id_pattern: None,
            type_selection: TypeSelection::of_alternatives(vec![vec![VEHICLE.parse::<EntityTypeIri>().expect("a well-formed IRI")]]),
        }],
        geo: Some(CompiledGeoQuery::new(
            GeoRel::Near {
                max_distance: Some(PositiveDistance::from_str("1000").expect("a positive distance")),
                min_distance: None,
            },
            origin(),
            LOCATION.as_str().parse().expect("an absolute IRI"),
        )),
        ..EntitySelection::default()
    };
    Arc::new(CompiledEntityQuery::builder().selection(selection).build())
}

/// What a page of a query read: its heads, the Entities read for them, and
/// what the store was asked for.
struct ReadPage {
    /// The heads of the page.
    outcome: PageHeads,
    /// The Entities read for the heads, in order.
    entries: Vec<StoredEntry<RetrievedEntity>>,
    /// The head reads the store was asked for.
    asked: Vec<Asked>,
    /// The row reads the store was asked for.
    rows_asked: Vec<RowsAsked>,
}

/// The page `window` selects among `vehicles` Vehicles, counted as `count`
/// asks and its instances read with their system times as `instance_times`
/// asks, with what the store was asked for.
async fn page(vehicles: u32, window: &PageWindow, count: CountPolicy, instance_times: InstanceSystemTimes) -> ReadPage {
    let store = EveryNth::holding(vehicles, 100);
    let service = service_querying_through(
        Arc::clone(&store) as Arc<dyn EntityQueryStore>,
        SpatialAcceleration::CommitSynchronous(seeded(vehicles)),
    );
    let query = near_origin();
    let outcome = service
        .page_heads(&ContextTarget::Live, &query, window, count)
        .await
        .expect("the double answers");
    let entries = service
        .page_entries(&ContextTarget::Live, &query, &outcome.heads, instance_times)
        .await
        .expect("the double answers")
        .try_collect()
        .await
        .expect("the double answers");
    let asked = store.asked.lock().expect("an unpoisoned record").clone();
    let rows_asked = store.rows_asked.lock().expect("an unpoisoned record").clone();
    ReadPage {
        outcome,
        entries,
        asked,
        rows_asked,
    }
}

/// A page of a query read whole: how many heads it read, the identifiers of
/// the Entities it kept, and what the store was asked for.
struct WholePage {
    /// How many heads the read took.
    heads_read: u32,
    /// The total of the page, when it was counted.
    total_count: Option<i64>,
    /// The identifiers of the Entities read, in order.
    ids: Vec<Identifier>,
    /// The head reads the store was asked for.
    asked: Vec<Asked>,
    /// The row reads the store was asked for.
    rows_asked: Vec<RowsAsked>,
    /// The pages the store was asked to read whole.
    pages_asked: Vec<Asked>,
}

/// The page `window` selects among `vehicles` Vehicles, every `nth` a match,
/// read whole and counted as `count` asks, with what the store was asked for.
async fn whole_page(vehicles: u32, nth: u32, window: &PageWindow, count: CountPolicy) -> WholePage {
    let store = EveryNth::holding(vehicles, nth);
    let service = service_querying_through(
        Arc::clone(&store) as Arc<dyn EntityQueryStore>,
        SpatialAcceleration::CommitSynchronous(seeded(vehicles)),
    );
    let read = service
        .page_read(&ContextTarget::Live, &near_origin(), window, count, InstanceSystemTimes::Needed)
        .await
        .expect("the double answers");
    let entries: Vec<StoredEntry<RetrievedEntity>> = read.entries.try_collect().await.expect("the double answers");
    WholePage {
        heads_read: read.heads_read,
        total_count: read.total_count,
        ids: entries
            .iter()
            .map(|entry| match entry {
                StoredEntry::Read(row) => row.state.id().clone(),
                StoredEntry::Unreadable(id) => id.clone(),
            })
            .collect(),
        asked: store.asked.lock().expect("an unpoisoned record").clone(),
        rows_asked: store.rows_asked.lock().expect("an unpoisoned record").clone(),
        pages_asked: store.pages_asked.lock().expect("an unpoisoned record").clone(),
    }
}

/// 150 Vehicles fit the 404 candidates a page of 100 and its lookahead name,
/// so the chunk is every candidate, nothing can follow it, and the store
/// reads the page whole in one call: its two matches, both kept.
#[tokio::test]
async fn a_settled_page_is_read_with_one_query_page_call() {
    let read = whole_page(150, 100, &PageWindow::offset(100, 0), CountPolicy::Omit).await;
    assert_eq!(read.ids, numbered(&[0, 100]));
    assert_eq!(read.heads_read, 2);
    assert_eq!(
        read.pages_asked,
        vec![Asked {
            window: PageWindow::offset(100, 0),
            candidates: Some((150, CandidateExtent::Complete)),
            count: CountPolicy::Omit,
        }]
    );
    assert_eq!(read.asked, Vec::<Asked>::new());
    assert_eq!(read.rows_asked, Vec::<RowsAsked>::new());
}

/// The page windows and candidates of `asked`, in order.
fn windows(asked: &[Asked]) -> Vec<(PageWindow, Option<(usize, CandidateExtent)>)> {
    asked.iter().map(|asked| (asked.window.clone(), asked.candidates)).collect()
}

/// A page of 5 reads 6 heads, and the first 64 candidates hold 32 matches: the
/// prefix fills the window, so the store's one call is the page.
#[tokio::test]
async fn a_page_its_prefix_fills_is_read_with_one_query_page_call() {
    let read = whole_page(1000, 2, &PageWindow::offset(5, 0), CountPolicy::Omit).await;
    assert_eq!(read.ids, numbered(&[0, 2, 4, 6, 8]));
    assert_eq!(read.heads_read, 6);
    assert_eq!(
        windows(&read.pages_asked),
        vec![(PageWindow::offset(5, 0), Some((64, CandidateExtent::Prefix)))]
    );
    assert_eq!(read.asked, Vec::<Asked>::new());
    assert_eq!(read.rows_asked, Vec::<RowsAsked>::new());
}

/// A page of 5 reads 6 heads, which the first 64 candidates hold one of, so
/// the store answers its head alone, and the page is continued from it past
/// the prefix over two reads, `v0100` to `v0500`; the rows are read once, for
/// the 5 heads the page keeps, and the sixth says the collection goes on.
#[tokio::test]
async fn a_page_its_prefix_leaves_short_continues_from_its_heads_and_reads_rows_once() {
    let read = whole_page(1000, 100, &PageWindow::offset(5, 0), CountPolicy::Omit).await;
    assert_eq!(read.ids, numbered(&[0, 100, 200, 300, 400]));
    assert_eq!(read.heads_read, 6);
    assert_eq!(
        windows(&read.pages_asked),
        vec![(PageWindow::offset(5, 0), Some((64, CandidateExtent::Prefix)))]
    );
    assert_eq!(
        windows(&read.asked),
        vec![
            (PageWindow::after(5, vehicle(63)), Some((256, CandidateExtent::Prefix))),
            (PageWindow::after(2, vehicle(319)), Some((680, CandidateExtent::Complete))),
        ]
    );
    assert_eq!(
        read.rows_asked,
        vec![RowsAsked {
            heads: numbered(&[0, 100, 200, 300, 400]),
            instance_times: InstanceSystemTimes::Needed,
        }]
    );
}

/// The first 64 candidates hold the one match a page of 1 keeps and not the
/// head past it, so whether the collection goes on is read past the prefix:
/// `v0100` says it does, and none of its rows is read.
#[tokio::test]
async fn a_page_short_of_the_head_past_it_alone_is_continued_for_that_head() {
    let read = whole_page(1000, 100, &PageWindow::offset(1, 0), CountPolicy::Omit).await;
    assert_eq!(read.ids, numbered(&[0]));
    assert_eq!(read.heads_read, 2);
    assert_eq!(
        windows(&read.asked),
        vec![(PageWindow::after(1, vehicle(63)), Some((256, CandidateExtent::Prefix)))]
    );
    assert_eq!(read.rows_asked.iter().map(|rows| rows.heads.clone()).collect::<Vec<_>>(), vec![numbered(&[0])]);
}

/// Read descending before `v0950`, the first 64 candidates hold `v0900` and
/// the 256 before `v0886` hold `v0800` and the head past the page, `v0700`.
/// The page is presented ascending and its rows are read in that order.
#[tokio::test]
async fn a_backward_page_its_prefix_leaves_short_keeps_the_heads_nearest_its_cursor() {
    let window = PageWindow {
        limit: 2,
        start: PageStart::Cursor(Some(PageCursor::Before(vehicle(950)))),
    };
    let read = whole_page(1000, 100, &window, CountPolicy::Omit).await;
    assert_eq!(read.ids, numbered(&[800, 900]));
    assert_eq!(read.heads_read, 3);
    assert_eq!(
        read.rows_asked.iter().map(|rows| rows.heads.clone()).collect::<Vec<_>>(),
        vec![numbered(&[800, 900])]
    );
}

/// Clause 6.3.13: the total of a page its prefix leaves short is the one its
/// first read counted; its continuations count nothing.
#[tokio::test]
async fn a_counted_page_its_prefix_leaves_short_keeps_its_first_total() {
    let read = whole_page(1000, 100, &PageWindow::after(3, vehicle(0)), CountPolicy::Emit).await;
    assert_eq!(read.ids, numbered(&[100, 200, 300]));
    assert_eq!(read.total_count, Some(MATCHES));
    assert_eq!(read.pages_asked.iter().map(|asked| asked.count).collect::<Vec<_>>(), vec![CountPolicy::Emit]);
    assert!(!read.asked.is_empty() && read.asked.iter().all(|asked| asked.count == CountPolicy::Omit));
}

/// The first 124 candidates hold two matches, both skipped by the offset of
/// 20; the statement cannot say how many it skipped, so the page is read
/// again without the narrowing.
#[tokio::test]
async fn an_offset_page_its_prefix_leaves_short_is_read_again_unnarrowed() {
    let read = whole_page(1000, 100, &PageWindow::offset(10, 20), CountPolicy::Omit).await;
    assert_eq!(read.ids, Vec::<Identifier>::new());
    assert_eq!(read.heads_read, 0);
    assert_eq!(
        windows(&read.pages_asked),
        vec![(PageWindow::offset(10, 20), Some((124, CandidateExtent::Prefix)))]
    );
    assert_eq!(windows(&read.asked), vec![(PageWindow::offset(11, 20), None)]);
}

/// The 99 Vehicles past `v0900` hold no match: 64 candidates leave the page
/// empty, and the 35 past them, every one left, end it.
#[tokio::test]
async fn a_page_without_a_match_is_read_through_every_candidate() {
    let read = whole_page(1000, 100, &PageWindow::after(10, vehicle(900)), CountPolicy::Omit).await;
    assert_eq!(read.ids, Vec::<Identifier>::new());
    assert_eq!(read.heads_read, 0);
    assert_eq!(
        windows(&read.asked),
        vec![(PageWindow::after(11, vehicle(964)), Some((35, CandidateExtent::Complete)))]
    );
}

fn ids(page: &ReadPage) -> Vec<Identifier> {
    page.entries
        .iter()
        .map(|entry| match entry {
            StoredEntry::Read(row) => row.state.id().clone(),
            StoredEntry::Unreadable(id) => id.clone(),
        })
        .collect()
}

fn numbered(numbers: &[u32]) -> Vec<Identifier> {
    numbers.iter().map(|number| vehicle(*number)).collect()
}

/// A page of 11 needs 44 candidates, held to the 64 a chunk names at least:
/// `v0000` to `v0063` hold one match. The next chunk is four times as large,
/// `v0064` to `v0319` with three, and the one after it would be 1 024, so it
/// names the 680 left, every one, with six.
#[tokio::test]
async fn a_short_prefix_page_continues_past_its_last_candidate() {
    let read = page(1000, &PageWindow::offset(11, 0), CountPolicy::Omit, InstanceSystemTimes::Needed).await;
    assert_eq!(ids(&read), numbered(&[0, 100, 200, 300, 400, 500, 600, 700, 800, 900]));
    assert_eq!(
        read.asked,
        vec![
            Asked {
                window: PageWindow::offset(11, 0),
                candidates: Some((64, CandidateExtent::Prefix)),
                count: CountPolicy::Omit,
            },
            Asked {
                window: PageWindow::after(10, vehicle(63)),
                candidates: Some((256, CandidateExtent::Prefix)),
                count: CountPolicy::Omit,
            },
            Asked {
                window: PageWindow::after(7, vehicle(319)),
                candidates: Some((680, CandidateExtent::Complete)),
                count: CountPolicy::Omit,
            },
        ]
    );
}

/// Read descending before `v0950`, the first 64 candidates hold `v0900` and
/// the 256 before `v0886` hold `v0800` and `v0700`; the page is presented
/// ascending.
#[tokio::test]
async fn a_backward_cursor_page_continues_before_its_first_candidate() {
    let window = PageWindow {
        limit: 3,
        start: PageStart::Cursor(Some(PageCursor::Before(vehicle(950)))),
    };
    let read = page(1000, &window, CountPolicy::Omit, InstanceSystemTimes::Needed).await;
    assert_eq!(ids(&read), numbered(&[700, 800, 900]));
    assert_eq!(
        read.asked.iter().map(|asked| (asked.window.clone(), asked.candidates)).collect::<Vec<_>>(),
        vec![
            (window, Some((64, CandidateExtent::Prefix))),
            (
                PageWindow {
                    limit: 2,
                    start: PageStart::Cursor(Some(PageCursor::Before(vehicle(886)))),
                },
                Some((256, CandidateExtent::Prefix)),
            ),
        ]
    );
}

/// The first 124 candidates hold two matches, both skipped by the offset of
/// 20; the statement cannot say how many it skipped, so the page is read
/// again without the narrowing.
#[tokio::test]
async fn an_offset_page_past_its_matches_is_read_unnarrowed() {
    let read = page(1000, &PageWindow::offset(11, 20), CountPolicy::Omit, InstanceSystemTimes::Needed).await;
    assert_eq!(ids(&read), Vec::<Identifier>::new());
    assert_eq!(
        read.asked.iter().map(|asked| (asked.window.clone(), asked.candidates)).collect::<Vec<_>>(),
        vec![
            (PageWindow::offset(11, 20), Some((124, CandidateExtent::Prefix))),
            (PageWindow::offset(11, 20), None),
        ]
    );
}

/// 150 Vehicles fit the 404 candidates a page of 101 names, so the chunk is
/// every candidate and its two matches are the page.
#[tokio::test]
async fn a_complete_chunk_ends_the_page() {
    let read = page(150, &PageWindow::offset(101, 0), CountPolicy::Omit, InstanceSystemTimes::Needed).await;
    assert_eq!(ids(&read), numbered(&[0, 100]));
    assert_eq!(read.outcome.read_through, ReadThrough::EveryMatch);
    assert_eq!(read.asked.len(), 1);
    assert_eq!(read.asked[0].candidates, Some((150, CandidateExtent::Complete)));
}

/// A counted page past a cursor counts its matches on its own, and the
/// continuations past its candidates count nothing. Past `v0000` the page
/// reads the nine matches `v0100` to `v0900`.
#[tokio::test]
async fn a_continued_page_keeps_the_first_total() {
    let read = page(1000, &PageWindow::after(11, vehicle(0)), CountPolicy::Emit, InstanceSystemTimes::Needed).await;
    assert_eq!(read.outcome.total_count, Some(MATCHES));
    assert_eq!(ids(&read), numbered(&[100, 200, 300, 400, 500, 600, 700, 800, 900]));
    assert_eq!(
        read.asked.iter().map(|asked| asked.count).collect::<Vec<_>>(),
        vec![CountPolicy::Emit, CountPolicy::Omit, CountPolicy::Omit]
    );
}

/// A page continued over three head reads reads its rows once, for the heads
/// of the completed page alone, with the instances' own system times as its
/// caller chose.
#[tokio::test]
async fn a_continued_page_continues_over_heads() {
    for instance_times in [InstanceSystemTimes::Needed, InstanceSystemTimes::Unneeded] {
        let read = page(1000, &PageWindow::offset(11, 0), CountPolicy::Omit, instance_times).await;
        assert_eq!(read.asked.len(), 3);
        assert_eq!(
            read.rows_asked,
            vec![RowsAsked {
                heads: numbered(&[0, 100, 200, 300, 400, 500, 600, 700, 800, 900]),
                instance_times,
            }]
        );
    }
}
