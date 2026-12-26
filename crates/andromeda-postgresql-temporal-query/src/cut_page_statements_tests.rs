//! The statements a page whose streams can be cut reads before and with its
//! history (clause 6.3.10): how far every stream fills it, the edge of every
//! stream, the instances each keeps of a backward cut, the family of each
//! stream's first instance, and the history bounded by the common cut.

use crate::{
    capped_count::InstanceCount,
    history::build_temporal_history_query,
    kept_counts::build_kept_counts_query,
    page_edges::build_page_edges_query,
    page_fill::build_page_fill_query,
    stream_bound::StreamBound,
    stream_openings::build_stream_openings_query,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_page::{DirectedPage, InstancePage},
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_postgresql_query::{history_source::HistoryBranch, query_names::QueryNames};
use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_snapshot::statement_snapshot, unnest::UnnestAliased};
use chrono::{DateTime, Utc};
use sea_query::SelectStatement;
use std::num::NonZeroU32;

fn at(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("a valid instant").get()
}

/// The two Entities of the page every test reads.
fn page() -> Vec<Identifier> {
    (1..=2)
        .map(|number| format!("urn:ngsi-ld:Sensor:{number}").parse().expect("a valid identifier"))
        .collect()
}

/// The instances observed over `interval`, read as `page`.
fn compiled(page: InstancePage, interval: TimeInterval) -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(interval).build())
        .instances(InstanceSelection::builder().page(page).build())
        .representation(
            Representation::builder()
                .format(TemporalFormat::Normalized)
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

fn forward_after() -> CompiledTemporalQuery {
    compiled(InstancePage::Forward { size: 100 }, TimeInterval::After(at("2026-01-01T00:00:00Z")))
}

fn backward_before() -> CompiledTemporalQuery {
    compiled(
        InstancePage::Backward {
            size: 1000,
            requested: NonZeroU32::new(5000).expect("a positive lastN"),
        },
        TimeInterval::Before(at("2026-06-01T00:00:00Z")),
    )
}

/// The page `compiled` walks every stream with.
fn directed(compiled: &CompiledTemporalQuery) -> DirectedPage {
    compiled.instances.page.directed().expect("a page walking every stream")
}

/// One past a `temporal.query.max_edge_group` of 100 000.
const GROUP_CAP: InstanceCount = InstanceCount::UpTo(100_001);

/// The statement finding how far each stream fills the page of `compiled`.
fn fill(compiled: &CompiledTemporalQuery) -> UnnestAliased<SelectStatement> {
    build_page_fill_query(&HistoryBranch::live_recorded(), &page(), compiled, &QueryNames::default(), directed(compiled)).expect("a renderable scan")
}

/// Clause 6.3.10 forwards over an `after` window: one scan of each stream from
/// its least recent instant, limited to the 100 instances the page counts,
/// finds the first of them, how many there are and how many lie on the
/// inclusive lower bound (clause 4.11).
#[test]
fn the_fill_statement_of_a_forward_page_scans_each_stream_once_up_to_the_page() {
    assert_statement_snapshot!(
        "cut-page-statements-the-fill-statement-of-a-forward-page-after-an-instant",
        fill(&forward_after())
    );
}

/// Backwards each stream is scanned from its most recent instant, and no
/// instance lies on a lower bound the page leaves uncounted.
#[test]
fn the_fill_statement_of_a_backward_page_scans_each_stream_from_its_most_recent_instant() {
    assert_statement_snapshot!("cut-page-statements-the-fill-statement-of-a-backward-page", fill(&backward_before()));
}

/// The live branch reads a stream's queued entries beside its recorded rows,
/// each part scanned up to the page, so fewer instants than the page counts
/// are every one there is.
#[test]
fn the_fill_statement_scans_a_streams_queued_entries_beside_its_rows() {
    let forward = forward_after();
    let statement = build_page_fill_query(&HistoryBranch::live(), &page(), &forward, &QueryNames::default(), directed(&forward)).expect("a renderable scan");
    assert_statement_snapshot!("cut-page-statements-the-fill-statement-over-queued-entries", statement);
}

/// Clause 6.3.10 forwards over an `after` window: each stream's first instant
/// in the window, its edge, whether it runs on, its edge group and, for a
/// stream opening on the inclusive lower bound, the group there, each group
/// counted up to the cap, and no value column.
#[test]
fn the_edge_statement_of_a_forward_page_after_an_instant_counts_its_lower_bound_group() {
    let forward = forward_after();
    let statement = build_page_edges_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &forward,
        &QueryNames::default(),
        directed(&forward),
        GROUP_CAP,
    )
    .expect("a renderable edge read");
    assert_statement_snapshot!("cut-page-statements-the-edge-statement-of-a-forward-page-after-an-instant", statement);
}

/// A `between` window opens inclusively too (clause 4.11), so a forward page
/// over it counts the group on its opening instant.
#[test]
fn the_edge_statement_of_a_forward_page_between_two_instants_counts_its_lower_bound_group() {
    let between = compiled(
        InstancePage::Forward { size: 100 },
        TimeInterval::Between {
            from: at("2026-01-01T00:00:00Z"),
            to: at("2026-02-01T00:00:00Z"),
        },
    );
    let statement = build_page_edges_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &between,
        &QueryNames::default(),
        directed(&between),
        GROUP_CAP,
    )
    .expect("a renderable edge read");
    assert_statement_snapshot!("cut-page-statements-the-edge-statement-of-a-forward-page-between-two-instants", statement);
}

/// A backward page counts every instance from the most recent one, so it
/// reads no lower bound group, and its first instant is the most recent.
#[test]
fn the_edge_statement_of_a_backward_page_counts_no_lower_bound_group() {
    let backward = backward_before();
    let statement = build_page_edges_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &backward,
        &QueryNames::default(),
        directed(&backward),
        GROUP_CAP,
    )
    .expect("a renderable edge read");
    assert_statement_snapshot!("cut-page-statements-the-edge-statement-of-a-backward-page", statement);
}

/// The refusal of a group above the bound reports its size, so the edges of
/// the Entity refused are read again counting every group whole.
#[test]
fn the_exact_edge_statement_counts_every_group_whole() {
    let one = &page()[..1];
    let forward = forward_after();
    let statement = build_page_edges_query(
        &HistoryBranch::live_recorded(),
        one,
        &forward,
        &QueryNames::default(),
        directed(&forward),
        InstanceCount::Exact,
    )
    .expect("a renderable edge read");
    assert_statement_snapshot!("cut-page-statements-the-exact-edge-statement", statement);
}

/// A backward page's continuation asks for the rest of the client's `lastN`,
/// so each stream's instances at or after the cut are counted up to it.
#[test]
fn the_kept_count_statement_counts_each_stream_up_to_the_last_n() {
    let backward = backward_before();
    let statement = build_kept_counts_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &backward,
        &QueryNames::default(),
        directed(&backward).direction,
        (at("2026-05-01T00:00:00Z"), 5000),
    )
    .expect("a renderable count");
    assert_statement_snapshot!("cut-page-statements-the-kept-count-statement", statement);
}

/// Forwards each stream is read at or before the common cut, with no edge of
/// its own, every row saying its stream is whole.
#[test]
fn the_history_statement_at_a_forward_cut_reads_each_stream_to_the_cut() {
    let statement = build_temporal_history_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &forward_after(),
        &QueryNames::default(),
        StreamBound::CommonCut(Some(at("2026-01-01T01:39:00Z"))),
    )
    .expect("a renderable history read");
    assert_statement_snapshot!("cut-page-statements-the-history-statement-at-a-forward-cut", statement);
}

/// Backwards each stream is read at or after the common cut.
#[test]
fn the_history_statement_at_a_backward_cut_reads_each_stream_from_the_cut() {
    let statement = build_temporal_history_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &backward_before(),
        &QueryNames::default(),
        StreamBound::CommonCut(Some(at("2026-05-01T00:00:00Z"))),
    )
    .expect("a renderable history read");
    assert_statement_snapshot!("cut-page-statements-the-history-statement-at-a-backward-cut", statement);
}

/// No stream was cut, so each fits its own page and every instance of the
/// window is read, still stream by stream.
#[test]
fn the_history_statement_without_a_cut_reads_every_instance_of_the_window() {
    let statement = build_temporal_history_query(
        &HistoryBranch::live_recorded(),
        &page(),
        &forward_after(),
        &QueryNames::default(),
        StreamBound::CommonCut(None),
    )
    .expect("a renderable history read");
    assert_statement_snapshot!("cut-page-statements-the-history-statement-without-a-cut", statement);
}

/// A forward page's first instance of a stream is its least recent in the
/// window, read for its family alone.
#[test]
fn the_opening_statement_of_a_forward_page_reads_each_stream_s_least_recent_instance() {
    let forward = forward_after();
    let statement = build_stream_openings_query(&HistoryBranch::live_recorded(), &page(), &forward, &QueryNames::default(), directed(&forward))
        .expect("a renderable opening read");
    assert_statement_snapshot!("cut-page-statements-the-opening-statement-of-a-forward-page", statement);
}

/// A backward page's first instance of a stream is its least recent at or
/// after the stream's edge.
#[test]
fn the_opening_statement_of_a_backward_page_reads_each_stream_from_its_edge() {
    let backward = backward_before();
    let statement = build_stream_openings_query(&HistoryBranch::live_recorded(), &page(), &backward, &QueryNames::default(), directed(&backward))
        .expect("a renderable opening read");
    assert_statement_snapshot!("cut-page-statements-the-opening-statement-of-a-backward-page", statement);
}

/// The edge statement of `compiled`, its whitespace collapsed to single
/// spaces.
fn edge_statement_text(compiled: &CompiledTemporalQuery) -> String {
    let statement = build_page_edges_query(
        &HistoryBranch::live_recorded(),
        &page(),
        compiled,
        &QueryNames::default(),
        directed(compiled),
        GROUP_CAP,
    )
    .expect("a renderable edge read");
    statement_snapshot(&statement).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lower bound group a page without an inclusive lower bound projects:
/// a `bigint` zero, the type the reader decodes every count as, where a bare
/// `0` is an `integer`.
const NO_LOWER_GROUP: &str = r#", 0::bigint AS "lower_group""#;

/// The lower bound group a forward page over an inclusive lower bound
/// projects: the capped `COUNT(*)`, a `bigint`, or a `bigint` zero.
const COUNTED_LOWER_GROUP: &str = r#"ELSE 0::bigint END ) AS "lower_group""#;

#[test]
fn the_lower_group_of_a_forward_page_after_an_instant_is_a_bigint() {
    assert!(edge_statement_text(&forward_after()).contains(COUNTED_LOWER_GROUP));
}

#[test]
fn the_lower_group_of_a_forward_page_between_two_instants_is_a_bigint() {
    let between = compiled(
        InstancePage::Forward { size: 100 },
        TimeInterval::Between {
            from: at("2026-01-01T00:00:00Z"),
            to: at("2026-02-01T00:00:00Z"),
        },
    );
    assert!(edge_statement_text(&between).contains(COUNTED_LOWER_GROUP));
}

#[test]
fn the_lower_group_of_a_forward_page_before_an_instant_is_a_bigint_zero() {
    let before = compiled(InstancePage::Forward { size: 100 }, TimeInterval::Before(at("2026-06-01T00:00:00Z")));
    assert!(edge_statement_text(&before).contains(NO_LOWER_GROUP));
}

#[test]
fn the_lower_group_of_a_forward_page_over_an_unbounded_window_is_a_bigint_zero() {
    let unbounded = compiled(InstancePage::Forward { size: 100 }, TimeInterval::Unbounded);
    assert!(edge_statement_text(&unbounded).contains(NO_LOWER_GROUP));
}

#[test]
fn the_lower_group_of_a_backward_page_before_an_instant_is_a_bigint_zero() {
    assert!(edge_statement_text(&backward_before()).contains(NO_LOWER_GROUP));
}

#[test]
fn the_lower_group_of_a_backward_page_after_an_instant_is_a_bigint_zero() {
    let backward_after = compiled(
        InstancePage::Backward {
            size: 19,
            requested: NonZeroU32::new(25).expect("a positive lastN"),
        },
        TimeInterval::After(at("2023-12-31T00:00:00Z")),
    );
    assert!(edge_statement_text(&backward_after).contains(NO_LOWER_GROUP));
}
