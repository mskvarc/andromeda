//! How a page counts each stream's instances to its edge, and the cut, the
//! refusal and the range a response settles from the edges of its streams.

use crate::temporal::page_cut::{PageCounting, PageCut, first_edge_group_above, largest_kept_edge_group};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    stream_edge::{StreamEdge, StreamEdgeRecord},
};
use andromeda_ngsi_ld_query::temporal::{
    instance_page::{DirectedPage, PageDirection},
    window::TimeInterval,
};
use chrono::{DateTime, Duration, TimeZone, Utc};
use std::{num::NonZeroU32, slice};

fn minute(offset: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).single().expect("valid instant") + Duration::minutes(offset)
}

fn minutes(offsets: &[i64]) -> Vec<DateTime<Utc>> {
    offsets.iter().map(|offset| minute(*offset)).collect()
}

fn backward() -> PageDirection {
    PageDirection::Backward {
        requested: NonZeroU32::new(50).expect("a positive lastN"),
    }
}

/// How a page of `size` running in `direction` counts over `interval`.
fn counting(direction: PageDirection, size: u32, interval: TimeInterval) -> PageCounting {
    PageCounting::new(DirectedPage { direction, size }, interval)
}

/// The record of a stream of `speed` whose first instant in the window is
/// `minute(first)`, whose page ends at `edge` (its minute, its group and
/// whether the stream runs on), and whose lower bound group is `lower_group`.
fn record(first: i64, edge: Option<(i64, u64, StreamExtent)>, lower_group: u64) -> StreamEdgeRecord {
    StreamEdgeRecord {
        attribute_name: "https://example.com/speed".parse().expect("a valid attribute name"),
        dataset_id: None,
        first: minute(first),
        edge: edge.map(|(instant, group, extent)| StreamEdge {
            instant: minute(instant),
            group,
            extent,
        }),
        lower_group,
    }
}

/// Clause 6.3.10: a page of 2 over 01, 02 and 03 ends at its second instance
/// and runs on; over 01 and 02 alone it holds every instance; over 01 alone it
/// has no edge.
#[test]
fn a_page_s_edge_is_its_last_counted_instance_and_it_runs_on_past_it() {
    let forward = counting(PageDirection::Forward, 2, TimeInterval::Unbounded);
    pretty_assertions::assert_eq!(forward.edge(&minutes(&[1, 2, 3])), Some((minute(2), StreamExtent::Cut)));
    pretty_assertions::assert_eq!(forward.edge(&minutes(&[1, 2])), Some((minute(2), StreamExtent::Whole)));
    pretty_assertions::assert_eq!(forward.edge(&minutes(&[1])), None);
}

/// The instances sharing the edge's instant are held whole, so a stream runs
/// on only past the group at its edge.
#[test]
fn a_page_ending_on_a_group_runs_on_only_past_the_group() {
    let forward = counting(PageDirection::Forward, 2, TimeInterval::Unbounded);
    pretty_assertions::assert_eq!(forward.edge(&minutes(&[1, 2, 2, 2])), Some((minute(2), StreamExtent::Whole)));
    pretty_assertions::assert_eq!(forward.edge(&minutes(&[1, 2, 2, 3])), Some((minute(2), StreamExtent::Cut)));
}

/// Clause 4.11 makes `after` inclusive, and a forward page leaves the
/// instances on its lower bound uncounted: they ended the previous page.
#[test]
fn a_forward_page_leaves_the_instances_on_its_lower_bound_uncounted() {
    let after = counting(PageDirection::Forward, 2, TimeInterval::After(minute(0)));
    pretty_assertions::assert_eq!(after.uncounted, Some(minute(0)));
    pretty_assertions::assert_eq!(after.edge(&minutes(&[0, 0, 1, 2, 3])), Some((minute(2), StreamExtent::Cut)));
    let before = counting(PageDirection::Forward, 2, TimeInterval::Before(minute(9)));
    pretty_assertions::assert_eq!(before.uncounted, None);
}

/// A backward page walks from the most recent instance and counts every one.
#[test]
fn a_backward_page_walks_from_the_most_recent_instance() {
    let backward = counting(
        backward(),
        2,
        TimeInterval::Between {
            from: minute(0),
            to: minute(9),
        },
    );
    pretty_assertions::assert_eq!(backward.uncounted, None);
    let walked = backward.walked(minutes(&[1, 4, 2, 3]));
    pretty_assertions::assert_eq!(walked, minutes(&[4, 3, 2, 1]));
    pretty_assertions::assert_eq!(backward.edge(&walked), Some((minute(3), StreamExtent::Cut)));
}

/// A page of 4 ends on a group of 30 at 02, counted up to 21, which the cut
/// there keeps, so it passes a bound of 20.
#[test]
fn an_edge_group_the_cut_keeps_counts_toward_the_bound() {
    let held = record(1, Some((2, 21, StreamExtent::Cut)), 0);
    let cut = PageCut::of_edges(slice::from_ref(&held), PageDirection::Forward);
    pretty_assertions::assert_eq!(cut.map(|cut| cut.boundary), Some(minute(2)));
    pretty_assertions::assert_eq!(largest_kept_edge_group(&[held], cut), 21);
}

/// The second entity's page ends on a group of 21 at 05, past the cut the
/// first entity's stream makes at 02, so its group does not count and the
/// response is not refused.
#[test]
fn an_edge_group_past_the_cut_does_not_count() {
    let records = [
        vec![record(1, Some((2, 2, StreamExtent::Cut)), 0)],
        vec![record(4, Some((5, 21, StreamExtent::Cut)), 0)],
    ];
    let cut = PageCut::common(records.iter().filter_map(|streams| PageCut::of_edges(streams, PageDirection::Forward)));
    pretty_assertions::assert_eq!(cut.map(|cut| cut.boundary), Some(minute(2)));
    pretty_assertions::assert_eq!(largest_kept_edge_group(&records[1], cut), 0);
    let entities = records.iter().enumerate().map(|(entity, streams)| (entity, streams.as_slice()));
    pretty_assertions::assert_eq!(first_edge_group_above(entities, cut, 20), None);
}

/// The page keeps the uncounted group on its lower bound, so it counts toward
/// the bound with or without a cut.
#[test]
fn a_forward_lower_bound_group_counts_toward_the_bound() {
    let held = record(1, None, 21);
    pretty_assertions::assert_eq!(largest_kept_edge_group(slice::from_ref(&held), None), 21);
    let entities = [(0, slice::from_ref(&held))];
    pretty_assertions::assert_eq!(first_edge_group_above(entities, None, 20), Some(0));
}

/// A stream whose edge is not cut imposes nothing, and streams none of which
/// was cut make no cut.
#[test]
fn edges_of_streams_none_of_which_was_cut_make_no_cut() {
    let records = [record(1, Some((5, 1, StreamExtent::Whole)), 0), record(3, None, 0)];
    pretty_assertions::assert_eq!(PageCut::of_edges(&records, PageDirection::Forward), None);
}

/// `speed` opens at 01 and is cut at 10, `fuel` opens at 05: the range runs
/// from 01 to the cut. Backwards a cut at 21 keeps `fuel` from 30 and empties
/// `speed`, whose most recent instant is 20, so the range runs from the cut to
/// 30.
#[test]
fn the_observed_span_runs_from_the_nearest_kept_first_instant_to_the_cut() {
    let forward_cut = PageCut {
        direction: PageDirection::Forward,
        boundary: minute(10),
    };
    let forward = [record(1, Some((10, 1, StreamExtent::Cut)), 0), record(5, Some((14, 1, StreamExtent::Cut)), 0)];
    pretty_assertions::assert_eq!(forward_cut.observed_span(&forward), Some((minute(1), minute(10))));
    let backward_cut = PageCut {
        direction: backward(),
        boundary: minute(21),
    };
    let backward = [record(20, Some((11, 1, StreamExtent::Cut)), 0), record(30, Some((21, 1, StreamExtent::Cut)), 0)];
    assert!(backward_cut.empties(&backward[0]));
    assert!(!backward_cut.empties(&backward[1]));
    pretty_assertions::assert_eq!(backward_cut.observed_span(&backward), Some((minute(21), minute(30))));
}
