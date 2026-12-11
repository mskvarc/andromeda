//! The one boundary a partial temporal response is cut at (clause 6.3.10).
//!
//! Every attribute stream of a temporal read is paged on its own: the store
//! keeps the first page of each and reports whether each holds instances in
//! the window beyond it. One response carries one `Content-Range`, though, and a client
//! resumes the whole response from its `range-end`. If attribute A was cut at
//! 01:19 while attribute B ran on to 01:22, a client resuming forwards from
//! 01:22 would never see A's instances between the two. So every stream of every
//! entity in the response is cut at the same instant: forwards at the earliest
//! instant any cut stream stopped at, backwards at the latest instant any cut
//! stream started from. A stream the common cut leaves empty stays in the
//! response as an attribute with no instances, so a client reading the page by
//! attribute still finds it.
//!
//! The cut, the refusal of an edge group too large and the range a response
//! reports are settled either from the rows of every page, once they are read,
//! or from the edge of every stream ([`StreamEdgeRecord`]), read before any
//! value. Both settle the same cut, refusal and range for the same history.

use crate::temporal::{entity::is_scope_attribute, history_row::TimeRange};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, stream_edge::StreamEdgeRecord, temporal_document::TemporalDocument};
use andromeda_ngsi_ld_query::temporal::{
    instance_page::{DirectedPage, InstancePage, PageDirection},
    window::TimeInterval,
};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// The instant every stream of a partial response is cut at, and the side of
/// it that is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageCut {
    /// Whether the page runs forwards or backwards.
    pub direction: PageDirection,
    /// The last instant a forward page keeps, or the first instant a backward
    /// page keeps.
    pub boundary: DateTime<Utc>,
}

impl PageCut {
    /// The common cut of a response made of several entities' pages, or `None`
    /// when no stream of any of them was cut.
    ///
    /// Each entity contributes the cut its own page reading implies; forwards
    /// the earliest of them wins and backwards the latest, which is what keeps
    /// every instance the response leaves out beyond its `range-end`.
    #[must_use]
    pub fn common(cuts: impl IntoIterator<Item = PageCut>) -> Option<PageCut> {
        cuts.into_iter().reduce(|left, right| {
            if left.direction.nearer(left.boundary, right.boundary) == left.boundary {
                left
            } else {
                right
            }
        })
    }

    /// The cut one entity's page reading implies, or `None` when the page left
    /// no instance of any stream out.
    ///
    /// A stream was cut when the store reported instances in the window
    /// beyond the page it kept. Scope history carries no position on the
    /// requested axis (clause 4.18 makes a Scope valid over a span rather than
    /// at an instant), so it takes no part in the cut.
    #[must_use]
    pub fn of_page(rows: &[TemporalHistoryRow], timeproperty: TimeProp, direction: PageDirection) -> Option<PageCut> {
        let mut streams: HashMap<StreamKey<'_>, StreamPage> = HashMap::new();
        for row in rows.iter().filter(|row| !is_scope_attribute(&row.attribute_name)) {
            let stream = streams.entry((&row.attribute_name, row.dataset_id.as_ref())).or_default();
            if row.stream_extent == StreamExtent::Cut {
                stream.extent = StreamExtent::Cut;
            }
            if let Some(instant) = row.time_axis(timeproperty) {
                stream.first = Some(stream.first.map_or(instant, |first| first.min(instant)));
                stream.last = Some(stream.last.map_or(instant, |last| last.max(instant)));
            }
        }
        let boundary = streams
            .into_values()
            .filter(StreamPage::was_cut)
            .filter_map(|stream| match direction {
                PageDirection::Forward => stream.last,
                PageDirection::Backward { .. } => stream.first,
            })
            .reduce(|left, right| direction.nearer(left, right))?;
        Some(PageCut { direction, boundary })
    }

    /// The cut the edges of one entity's streams imply, or `None` when no
    /// stream of it holds an instance beyond its edge.
    ///
    /// A page keeps every instance of a stream up to its edge, so the edge of
    /// a stream that was cut is the last instant its page holds forwards and
    /// the first backwards: this is the cut [`PageCut::of_page`] finds in the
    /// rows of the same page.
    #[must_use]
    pub fn of_edges(records: &[StreamEdgeRecord], direction: PageDirection) -> Option<PageCut> {
        let boundary = records
            .iter()
            .filter_map(|record| record.edge)
            .filter(|edge| edge.extent == StreamExtent::Cut)
            .map(|edge| edge.instant)
            .reduce(|left, right| direction.nearer(left, right))?;
        Some(PageCut { direction, boundary })
    }

    /// Whether an instance at `instant` stays in the response under this cut.
    #[must_use]
    pub fn holds(&self, instant: DateTime<Utc>) -> bool {
        self.direction.holds(self.boundary, instant)
    }

    /// Whether this cut leaves the stream `record` describes without an
    /// instance: its first instant in the direction of the page lies beyond
    /// the cut, and every other instance of it lies further.
    #[must_use]
    pub fn empties(&self, record: &StreamEdgeRecord) -> bool {
        !self.holds(record.first)
    }

    /// The least and most recent instants a response made at this cut carries
    /// of the streams `records` describe, or `None` when the cut leaves every
    /// one of them empty.
    ///
    /// The cut is the edge of a stream that was cut, whose page holds the
    /// instances at its edge, so the cut is the far end of the span. The near
    /// end is the first instant the cut keeps of any stream.
    #[must_use]
    pub fn observed_span<'a>(&self, records: impl IntoIterator<Item = &'a StreamEdgeRecord>) -> Option<TimeRange> {
        let nearest = records
            .into_iter()
            .map(|record| record.first)
            .filter(|first| self.holds(*first))
            .reduce(|left, right| self.direction.nearer(left, right))?;
        Some(match self.direction {
            PageDirection::Forward => (nearest, self.boundary),
            PageDirection::Backward { .. } => (self.boundary, nearest),
        })
    }

    /// The cut `page` makes of an evolution holding every instance of the
    /// window `interval` of each of its streams, or `None` when the page keeps
    /// every instance or no stream holds more than one page.
    ///
    /// Each stream is paged as the store pages one (clause 6.3.10). Its edge
    /// is the instant of its `size`-th instance in the direction of the page,
    /// and it was cut when it holds an instance beyond that edge. A forward
    /// page leaves the instances on the inclusive lower bound of `after` and
    /// `between` (clause 4.11) uncounted, since they are the group the
    /// previous page ended on. Scope history takes no part, as in
    /// [`PageCut::of_page`].
    #[must_use]
    pub fn of_whole_streams(document: &TemporalDocument, timeproperty: TimeProp, page: InstancePage, interval: TimeInterval) -> Option<PageCut> {
        let counting = PageCounting::new(page.directed()?, interval);
        let mut streams: HashMap<StreamKey<'_>, Vec<DateTime<Utc>>> = HashMap::new();
        for (name, instance) in document.instances().filter(|(name, _)| !is_scope_attribute(name)) {
            if let Some(instant) = instance.instant_on(timeproperty) {
                streams.entry((name, instance.dataset_id())).or_default().push(instant);
            }
        }
        let boundary = streams
            .into_values()
            .filter_map(|instants| match counting.edge(&counting.walked(instants))? {
                (edge, StreamExtent::Cut) => Some(edge),
                (_, StreamExtent::Whole) => None,
            })
            .reduce(|left, right| counting.direction.nearer(left, right))?;
        Some(PageCut {
            direction: counting.direction,
            boundary,
        })
    }

    /// Whether a row stays in the response under this cut.
    ///
    /// Scope history is kept whatever its instant; a row carrying no instant on
    /// the requested axis has no position relative to the cut and is left out.
    #[must_use]
    pub fn keeps(&self, row: &TemporalHistoryRow, timeproperty: TimeProp) -> bool {
        if is_scope_attribute(&row.attribute_name) {
            return true;
        }
        row.time_axis(timeproperty).is_some_and(|instant| self.direction.holds(self.boundary, instant))
    }

    /// The fewest instances this cut keeps of any attribute stream `rows`
    /// hold, or `None` when they hold no stream.
    ///
    /// A stream the cut leaves empty counts 0: it received nothing of the
    /// page, so a continuation still owes it every instance it asked for.
    /// Scope history and rows with no instant on the requested axis take no
    /// part, as they take none in the cut.
    #[must_use]
    pub fn fewest_kept(&self, rows: &[TemporalHistoryRow], timeproperty: TimeProp) -> Option<usize> {
        let mut streams: HashMap<StreamKey<'_>, usize> = HashMap::new();
        for row in rows
            .iter()
            .filter(|row| !is_scope_attribute(&row.attribute_name) && row.time_axis(timeproperty).is_some())
        {
            let kept = streams.entry((&row.attribute_name, row.dataset_id.as_ref())).or_default();
            if self.keeps(row, timeproperty) {
                *kept += 1;
            }
        }
        streams.into_values().min()
    }
}

/// How a page counts the instances of each stream it walks (clause 6.3.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageCounting {
    /// The direction the page walks each stream in.
    pub direction: PageDirection,
    /// The instances the page counts per stream.
    pub size: u32,
    /// The inclusive lower bound of an `after` or `between` window (clause
    /// 4.11), whose instances a forward page reads without counting them,
    /// since they are the group the previous page ended on; `None` on every
    /// other page.
    pub uncounted: Option<DateTime<Utc>>,
}

impl PageCounting {
    /// How `page` counts the instances of each stream over `interval`.
    #[must_use]
    pub const fn new(page: DirectedPage, interval: TimeInterval) -> PageCounting {
        let uncounted = match (page.direction, interval) {
            (PageDirection::Forward, TimeInterval::After(lower) | TimeInterval::Between { from: lower, .. }) => Some(lower),
            (PageDirection::Forward, TimeInterval::Unbounded | TimeInterval::Before(_)) | (PageDirection::Backward { .. }, _) => None,
        };
        PageCounting {
            direction: page.direction,
            size: page.size,
            uncounted,
        }
    }

    /// `instants` in the order the page walks them: the least recent first
    /// forwards, the most recent first backwards.
    #[must_use]
    pub fn walked(&self, instants: impl IntoIterator<Item = DateTime<Utc>>) -> Vec<DateTime<Utc>> {
        let mut walked: Vec<DateTime<Utc>> = instants.into_iter().collect();
        walked.sort_unstable();
        match self.direction {
            PageDirection::Forward => {}
            PageDirection::Backward { .. } => walked.reverse(),
        }
        walked
    }

    /// The edge of the page of the stream whose instants in the window are
    /// `walked`, in the order the page walks them: the instant of its
    /// `size`-th counted instance, beside whether the stream holds an
    /// instance beyond it, or `None` when it holds fewer.
    #[must_use]
    pub fn edge(&self, walked: &[DateTime<Utc>]) -> Option<(DateTime<Utc>, StreamExtent)> {
        let last_counted = usize::try_from(self.size).ok()?.checked_sub(1)?;
        let edge = *walked
            .iter()
            .filter(|instant| self.uncounted.is_none_or(|lower| **instant > lower))
            .nth(last_counted)?;
        let extent = if walked.iter().any(|instant| !self.direction.holds(edge, *instant)) {
            StreamExtent::Cut
        } else {
            StreamExtent::Whole
        };
        Some((edge, extent))
    }
}

/// One attribute stream: an attribute and the `datasetId` of its instances.
type StreamKey<'a> = (&'a AttributeName, Option<&'a Identifier>);

/// What one stream's page holds.
#[derive(Debug, Default)]
struct StreamPage {
    /// Whether the store reported instances of the stream beyond the page.
    extent: StreamExtent,
    /// The least recent instant kept.
    first: Option<DateTime<Utc>>,
    /// The most recent instant kept.
    last: Option<DateTime<Utc>>,
}

impl StreamPage {
    /// Whether the page left an instance of the stream out.
    const fn was_cut(&self) -> bool {
        matches!(self.extent, StreamExtent::Cut)
    }
}

/// The most instances of one stream that share one instant on the requested
/// axis, among the rows a page kept.
///
/// A page never splits such a group, so this is how far a page can overshoot
/// its size; the service refuses a group larger than its configured bound
/// rather than render it.
#[must_use]
pub fn largest_simultaneous_group<'a>(rows: impl IntoIterator<Item = &'a TemporalHistoryRow>, timeproperty: TimeProp) -> usize {
    let mut groups: HashMap<(StreamKey<'a>, DateTime<Utc>), usize> = HashMap::new();
    for row in rows.into_iter().filter(|row| !is_scope_attribute(&row.attribute_name)) {
        if let Some(instant) = row.time_axis(timeproperty) {
            *groups.entry(((&row.attribute_name, row.dataset_id.as_ref()), instant)).or_default() += 1;
        }
    }
    groups.into_values().max().unwrap_or(0)
}

/// The largest group of simultaneous instances of the first of `pages`, in
/// page order, whose rows a response cut at `cut` keeps a group of more than
/// `bound` instances of, or `None` when no page carries one.
///
/// A page never splits such a group, so it is the one part of a page its size
/// does not bound, and a response is refused rather than rendered with it
/// (clause 5.5.6 leaves the threshold to the implementation).
#[must_use]
pub fn first_group_above<'a>(
    pages: impl IntoIterator<Item = &'a [TemporalHistoryRow]>,
    cut: Option<PageCut>,
    timeproperty: TimeProp,
    bound: u64,
) -> Option<u64> {
    pages.into_iter().find_map(|rows| {
        let kept = rows.iter().filter(|row| cut.is_none_or(|cut| cut.keeps(row, timeproperty)));
        let group = u64::try_from(largest_simultaneous_group(kept, timeproperty)).unwrap_or(u64::MAX);
        (group > bound).then_some(group)
    })
}

/// The largest group of simultaneous instances a response cut at `cut`
/// keeps of the streams `records` describe, as far as the records count
/// their groups.
///
/// Two groups alone can hold more instances than a page counts: the group at
/// a stream's edge, whose instances past the page's last counted one are kept
/// with it, and, on a forward page, the group on the inclusive lower bound of
/// the window, which the page keeps without counting. Every other group the
/// page keeps lies wholly among its counted instances, so it holds fewer than
/// the page counts, which `temporal.query.max_last_n` and
/// `temporal.query.default_last_n` bound, and the configuration holds
/// `max_edge_group` at or above both: no other group can pass the bound.
#[must_use]
pub fn largest_kept_edge_group(records: &[StreamEdgeRecord], cut: Option<PageCut>) -> u64 {
    records
        .iter()
        .flat_map(|record| {
            let edge = record.edge.filter(|edge| cut.is_none_or(|cut| cut.holds(edge.instant))).map(|edge| edge.group);
            edge.into_iter().chain([record.lower_group])
        })
        .max()
        .unwrap_or(0)
}

/// The first of `entities`, in page order, whose streams a response cut at
/// `cut` keeps a group of more than `bound` instances of, as far as their
/// records count their groups ([`largest_kept_edge_group`]).
#[must_use]
pub fn first_edge_group_above<'a, Entity>(
    entities: impl IntoIterator<Item = (Entity, &'a [StreamEdgeRecord])>,
    cut: Option<PageCut>,
    bound: u64,
) -> Option<Entity> {
    entities
        .into_iter()
        .find_map(|(entity, records)| (largest_kept_edge_group(records, cut) > bound).then_some(entity))
}

#[cfg(test)]
mod edge_tests;

#[cfg(test)]
mod tests {
    use crate::temporal::page_cut::{PageCut, largest_simultaneous_group};
    use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument, slot::Slot};
    use andromeda_ngsi_ld_lexicon::{
        attribute_name::AttributeName,
        attribute_type::AttributeType,
        instance_identity::InstanceIdentity,
        time::{date_time::NgsiLdDateTime, rendering::instant_text},
        time_prop::TimeProp,
    };
    use andromeda_ngsi_ld_model::{
        entity_system_times::EntitySystemTimes,
        temporal::{StreamExtent, TemporalHistoryRow, TemporalValue, evolution_instance::EvolutionInstance, temporal_document::TemporalDocument},
    };
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_ngsi_ld_query::temporal::{
        instance_page::{InstancePage, PageDirection},
        window::TimeInterval,
    };
    use andromeda_ngsi_ld_vocabulary::expanded::properties as expanded_properties;
    use chrono::{DateTime, Duration, TimeZone, Utc};
    use indexmap::IndexMap;
    use std::num::NonZeroU32;
    use uuid::Uuid;

    fn minute(offset: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2020, 1, 1, 1, 0, 0).single().expect("valid instant") + Duration::minutes(offset)
    }

    /// One row of `attribute` observed at `minute(offset)` in a stream the
    /// page read to the `extent` given.
    fn row(attribute: &str, offset: i64, extent: StreamExtent) -> TemporalHistoryRow {
        TemporalHistoryRow {
            attribute_name: format!("https://example.com/{attribute}").parse().expect("valid attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            value: TemporalValue::Number {
                number: JsonNumber::from(offset),
                datatype: None,
            },
            observed_at: Some(minute(offset)),
            recorded_at: minute(offset),
            created_at: None,
            modified_at: None,
            instance: EvolutionInstance::Attribute(InstanceIdentity::Generated(Uuid::new_v4())),
            metadata: None,
            stream_extent: extent,
        }
    }

    /// A page holding the minutes `from..=to` of a stream read to `extent`.
    fn stream(attribute: &str, from: i64, to: i64, extent: StreamExtent) -> Vec<TemporalHistoryRow> {
        (from..=to).map(|offset| row(attribute, offset, extent)).collect()
    }

    /// `speed` holds 01:01-01:20 and `fuelLevel` 01:03-01:22,
    /// 20 of each; a forward page of 19 keeps 01:01-01:19 and 01:03-01:21.
    /// Both were cut, so the response ends at the earlier of their last
    /// instants, 01:19.
    #[test]
    fn a_forward_cut_is_the_earliest_last_instant_of_any_cut_stream() {
        let mut rows = stream("speed", 1, 19, StreamExtent::Cut);
        rows.extend(stream("fuelLevel", 3, 21, StreamExtent::Cut));
        let cut = PageCut::of_page(&rows, TimeProp::Observed, PageDirection::Forward).expect("both streams were cut");
        pretty_assertions::assert_eq!(cut.boundary, minute(19));
        assert!(
            rows.iter()
                .filter(|row| cut.keeps(row, TimeProp::Observed))
                .all(|row| row.observed_at <= Some(minute(19)))
        );
    }

    /// Backwards the response starts at the latest first instant of any cut
    /// stream: `speed` kept 01:02-01:20 and `fuelLevel` 01:04-01:22, so both
    /// are cut back to 01:04.
    #[test]
    fn a_backward_cut_is_the_latest_first_instant_of_any_cut_stream() {
        let mut rows = stream("speed", 2, 20, StreamExtent::Cut);
        rows.extend(stream("fuelLevel", 4, 22, StreamExtent::Cut));
        let direction = PageDirection::Backward {
            requested: NonZeroU32::new(20).expect("a positive lastN"),
        };
        let cut = PageCut::of_page(&rows, TimeProp::Observed, direction).expect("both streams were cut");
        pretty_assertions::assert_eq!(cut.boundary, minute(4));
        let kept = rows.iter().filter(|row| cut.keeps(row, TimeProp::Observed)).count();
        pretty_assertions::assert_eq!(kept, 17 + 19);
    }

    /// A stream the page kept whole imposes nothing, and a page that kept every
    /// stream whole is not partial at all.
    #[test]
    fn a_page_that_cut_no_stream_has_no_cut() {
        let mut rows = stream("speed", 1, 5, StreamExtent::Whole);
        rows.extend(stream("fuelLevel", 3, 9, StreamExtent::Whole));
        assert!(PageCut::of_page(&rows, TimeProp::Observed, PageDirection::Forward).is_none());
    }

    /// A stream that was not cut is still filtered to the common boundary, and
    /// one left with nothing is simply empty.
    #[test]
    fn an_uncut_stream_is_filtered_to_the_boundary_of_a_cut_one() {
        let mut rows = stream("speed", 1, 5, StreamExtent::Cut);
        rows.extend(stream("fuelLevel", 30, 32, StreamExtent::Whole));
        let cut = PageCut::of_page(&rows, TimeProp::Observed, PageDirection::Forward).expect("speed was cut");
        pretty_assertions::assert_eq!(cut.boundary, minute(5));
        assert!(
            rows.iter()
                .filter(|row| row.attribute_name.as_str().ends_with("fuelLevel"))
                .all(|row| !cut.keeps(row, TimeProp::Observed))
        );
    }

    /// Several entities of one query page share the cut: forwards the earliest
    /// boundary, backwards the latest.
    #[test]
    fn the_common_cut_of_several_entities_is_the_most_restrictive_one() {
        let forward = |offset| PageCut {
            direction: PageDirection::Forward,
            boundary: minute(offset),
        };
        pretty_assertions::assert_eq!(PageCut::common([forward(19), forward(7), forward(30)]), Some(forward(7)));
        let backward = |offset| PageCut {
            direction: PageDirection::Backward {
                requested: NonZeroU32::new(50).expect("a positive lastN"),
            },
            boundary: minute(offset),
        };
        pretty_assertions::assert_eq!(PageCut::common([backward(4), backward(9), backward(1)]), Some(backward(9)));
        pretty_assertions::assert_eq!(PageCut::common([]), None);
    }

    /// Scope history has no position on the axis and neither decides nor
    /// suffers the cut.
    #[test]
    fn scope_history_takes_no_part_in_the_cut() {
        let mut scope = row("unused", 50, StreamExtent::Cut);
        scope.attribute_name = expanded_properties::SCOPE.as_str().parse().expect("the scope IRI");
        let mut rows = stream("speed", 1, 5, StreamExtent::Cut);
        rows.push(scope.clone());
        let cut = PageCut::of_page(&rows, TimeProp::Observed, PageDirection::Forward).expect("speed was cut");
        pretty_assertions::assert_eq!(cut.boundary, minute(5));
        assert!(cut.keeps(&scope, TimeProp::Observed));
    }

    fn forward_cut_at(offset: i64) -> PageCut {
        PageCut {
            direction: PageDirection::Forward,
            boundary: minute(offset),
        }
    }

    /// `speed` keeps 01:01-01:19 and `fuelLevel` only 01:18 and 01:19 of its
    /// 01:18-01:30, so the sparsest stream received 2.
    #[test]
    fn the_fewest_kept_is_the_count_of_the_sparsest_stream() {
        let mut rows = stream("speed", 1, 25, StreamExtent::Cut);
        rows.extend(stream("fuelLevel", 18, 30, StreamExtent::Cut));
        pretty_assertions::assert_eq!(forward_cut_at(19).fewest_kept(&rows, TimeProp::Observed), Some(2));
    }

    #[test]
    fn a_stream_the_cut_leaves_empty_counts_zero() {
        let mut rows = stream("speed", 1, 19, StreamExtent::Cut);
        rows.extend(stream("fuelLevel", 20, 30, StreamExtent::Whole));
        pretty_assertions::assert_eq!(forward_cut_at(19).fewest_kept(&rows, TimeProp::Observed), Some(0));
    }

    #[test]
    fn scope_history_is_not_a_stream_the_fewest_kept_counts() {
        let mut scope = row("unused", 50, StreamExtent::Cut);
        scope.attribute_name = expanded_properties::SCOPE.as_str().parse().expect("the scope IRI");
        let mut rows = stream("speed", 1, 5, StreamExtent::Cut);
        rows.push(scope);
        pretty_assertions::assert_eq!(forward_cut_at(5).fewest_kept(&rows, TimeProp::Observed), Some(5));
    }

    /// Each `datasetId` of an attribute is a stream of its own.
    #[test]
    fn two_datasets_of_one_attribute_are_counted_apart() {
        let mut rows = stream("speed", 1, 3, StreamExtent::Cut);
        let mut other = stream("speed", 1, 7, StreamExtent::Cut);
        for row in &mut other {
            row.dataset_id = Some("urn:ngsi-ld:Dataset:other".parse().expect("a valid identifier"));
        }
        rows.extend(other);
        pretty_assertions::assert_eq!(forward_cut_at(19).fewest_kept(&rows, TimeProp::Observed), Some(3));
    }

    /// A row with no `observedAt` has no position on the axis and forms no
    /// stream the count could report as empty.
    #[test]
    fn rows_without_an_instant_on_the_axis_are_not_counted() {
        let mut rows = stream("speed", 1, 4, StreamExtent::Cut);
        let mut unobserved = row("fuelLevel", 2, StreamExtent::Whole);
        unobserved.observed_at = None;
        rows.push(unobserved);
        pretty_assertions::assert_eq!(forward_cut_at(19).fewest_kept(&rows, TimeProp::Observed), Some(4));
        pretty_assertions::assert_eq!(forward_cut_at(19).fewest_kept(&[], TimeProp::Observed), None);
    }

    /// Instances sharing one instant form one group, counted per stream.
    #[test]
    fn the_largest_group_counts_instances_sharing_one_instant_in_one_stream() {
        let mut rows = stream("speed", 1, 3, StreamExtent::Whole);
        rows.extend((0..4).map(|_| row("speed", 7, StreamExtent::Whole)));
        rows.extend((0..2).map(|_| row("fuelLevel", 7, StreamExtent::Whole)));
        pretty_assertions::assert_eq!(largest_simultaneous_group(&rows, TimeProp::Observed), 4);
        pretty_assertions::assert_eq!(largest_simultaneous_group(Vec::<TemporalHistoryRow>::new().iter(), TimeProp::Observed), 0);
    }

    /// An evolution holding every instance of the window of each stream
    /// `streams` names, each observed at the minutes given.
    fn whole_evolution(streams: &[(&str, &[i64])]) -> TemporalDocument {
        let attributes = streams
            .iter()
            .map(|(attribute, minutes)| {
                let name: AttributeName = format!("https://example.com/{attribute}").parse().expect("valid attribute name");
                let instances = minutes
                    .iter()
                    .map(|offset| {
                        let observed = instant_text(minute(*offset)).parse::<NgsiLdDateTime>().expect("an instant");
                        InstanceDocument::builder()
                            .family(Some(AttributeType::Property))
                            .observed_at(Some(Slot::Set(observed)))
                            .build()
                    })
                    .collect();
                (name, AttributeMember::Instances(instances))
            })
            .collect::<IndexMap<_, _>>();
        let entity = EntityDocument::new(
            Some("urn:ngsi-ld:Vehicle:1".parse().expect("an identifier")),
            vec!["https://example.com/Vehicle".parse().expect("a type")],
            None,
            None,
            attributes,
        );
        TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new())
    }

    /// The cut a forward page of `size` makes of `document` over `interval`.
    fn forward_whole(document: &TemporalDocument, size: u32, interval: TimeInterval) -> Option<PageCut> {
        PageCut::of_whole_streams(document, TimeProp::Observed, InstancePage::Forward { size }, interval)
    }

    /// Clause 6.3.10: a forward page of 2 over three instances ends at the
    /// second, and one over two instances leaves nothing out.
    #[test]
    fn a_whole_stream_longer_than_the_page_is_cut_at_its_page_edge() {
        let longer = whole_evolution(&[("speed", &[1, 2, 3])]);
        pretty_assertions::assert_eq!(
            forward_whole(&longer, 2, TimeInterval::Unbounded),
            Some(PageCut {
                direction: PageDirection::Forward,
                boundary: minute(2),
            })
        );
        let fitting = whole_evolution(&[("speed", &[1, 2])]);
        pretty_assertions::assert_eq!(forward_whole(&fitting, 2, TimeInterval::Unbounded), None);
    }

    /// The instances on the inclusive start of a `between` window ended the
    /// previous page, so a forward page does not count them.
    #[test]
    fn a_forward_page_leaves_the_instances_on_the_window_start_uncounted() {
        let document = whole_evolution(&[("speed", &[0, 1, 2, 3])]);
        let interval = TimeInterval::Between {
            from: minute(0),
            to: minute(10),
        };
        pretty_assertions::assert_eq!(forward_whole(&document, 2, interval).map(|cut| cut.boundary), Some(minute(2)));
    }

    /// A backward page counts from the most recent instance, and every
    /// stream is cut at the latest edge of the streams cut.
    #[test]
    fn a_backward_page_is_cut_at_the_latest_edge_of_its_cut_streams() {
        let document = whole_evolution(&[("speed", &[1, 2, 3, 4]), ("fuelLevel", &[5, 6, 7]), ("brand", &[1])]);
        let page = InstancePage::Backward {
            size: 2,
            requested: NonZeroU32::new(5).expect("five"),
        };
        let cut = PageCut::of_whole_streams(&document, TimeProp::Observed, page, TimeInterval::Unbounded).expect("a cut");
        pretty_assertions::assert_eq!(cut.boundary, minute(6));
    }

    /// A page answering `lastN` in full, or the whole window, cuts nothing.
    #[test]
    fn a_complete_page_cuts_no_whole_stream() {
        let document = whole_evolution(&[("speed", &[1, 2, 3])]);
        for page in [InstancePage::Whole, InstancePage::LastN { n: NonZeroU32::MIN }] {
            pretty_assertions::assert_eq!(PageCut::of_whole_streams(&document, TimeProp::Observed, page, TimeInterval::Unbounded), None);
        }
    }
}
