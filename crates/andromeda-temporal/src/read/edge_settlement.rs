//! What the edges of a page's streams settle before any value is read
//! (clause 6.3.10): the common cut, the Entity refused for an edge group
//! above the bound, the instants the range reports, the fewest instances the
//! cut keeps of any stream, and the attributes it leaves without an instance.
//!
//! Each is the engine's own decision over [`StreamEdgeRecord`]s, through the
//! same [`PageCut`] a page read whole settles over its rows. An Entity whose
//! edges, or on a backward page its kept counts, did not read back takes no
//! part: [`parted_streams`] sets its failure apart, and the page answers it
//! with a warning without reading its history.

use crate::{
    error::TemporalError,
    port::paged_history::{EntityStreams, StreamCount, StreamOpening},
    streamed_page::UnreadAttributes,
    temporal_invariant::TemporalInvariant,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::stream_edge::StreamEdgeRecord;
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use andromeda_ngsi_ld_render::temporal::{
    history_row::TimeRange,
    page_cut::{PageCut, first_edge_group_above},
};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// What the edges of a page settle.
#[derive(Debug)]
pub(crate) struct EdgeSettlement {
    /// The cut every stream of the page is made at, `None` when no stream
    /// holds an instance beyond its edge.
    pub(crate) cut: Option<PageCut>,
    /// The first Entity of the page, in its order, holding a group the cut
    /// keeps above the bound, as far as its edges count it.
    pub(crate) refused: Option<Identifier>,
    /// The least and most recent instants the response carries under the
    /// cut.
    pub(crate) observed: Option<TimeRange>,
    /// The attributes of each Entity every stream of which the cut leaves
    /// without an instance, in the order of the Entity's edges.
    pub(crate) emptied: Vec<(Identifier, Vec<AttributeName>)>,
}

impl EdgeSettlement {
    /// What `edges` settle for a page running in `direction` under an edge
    /// group bound of `bound`.
    pub(crate) fn of(edges: &[EntityStreams<StreamEdgeRecord>], direction: PageDirection, bound: u64) -> EdgeSettlement {
        let read = || {
            edges
                .iter()
                .filter_map(|entity| Some((&entity.entity_id, entity.streams.as_ref().ok()?.as_slice())))
        };
        let cut = PageCut::common(read().filter_map(|(_, records)| PageCut::of_edges(records, direction)));
        let refused = first_edge_group_above(read(), cut, bound).cloned();
        let observed = cut.and_then(|cut| cut.observed_span(read().flat_map(|(_, records)| records)));
        let emptied = cut.map_or_else(Vec::new, |cut| {
            read()
                .filter_map(|(entity_id, records)| {
                    let names = emptied_attributes(records, cut);
                    // clone: the settlement outlives the edges, and names the Entity whose attributes it lists.
                    (!names.is_empty()).then(|| (entity_id.clone(), names))
                })
                .collect()
        });
        EdgeSettlement {
            cut,
            refused,
            observed,
            emptied,
        }
    }
}

/// What `answered` holds of each Entity whose streams read back, in the
/// page's order, beside the failure of each Entity whose streams did not.
pub(crate) fn parted_streams<Stream>(answered: Vec<EntityStreams<Stream>>) -> (Vec<EntityStreams<Stream>>, UnreadAttributes) {
    let (read, failed): (Vec<_>, Vec<_>) = answered.into_iter().partition(|entity| entity.streams.is_ok());
    let failed = failed
        .into_iter()
        .filter_map(|EntityStreams { entity_id, streams }| Some((entity_id, Err(streams.err()?))))
        .collect();
    (read, failed)
}

/// The attributes of `records` every stream of which `cut` leaves without an
/// instance, in the order of `records`.
fn emptied_attributes(records: &[StreamEdgeRecord], cut: PageCut) -> Vec<AttributeName> {
    let mut attributes: IndexMap<&AttributeName, bool> = IndexMap::new();
    for record in records {
        let emptied = attributes.entry(&record.attribute_name).or_insert(true);
        *emptied = *emptied && cut.empties(record);
    }
    attributes.into_iter().filter(|(_, emptied)| *emptied).map(|(name, _)| name.clone()).collect()
}

/// The fewest instances `counts` say the cut keeps of any stream `edges`
/// hold, or `None` when they count no such stream.
///
/// A count is the store's for every stream of an Entity, and a stream holding
/// no instance in the window is no stream of the page, so only the streams
/// with an edge record count.
pub(crate) fn fewest_kept(edges: &[EntityStreams<StreamEdgeRecord>], counts: &[EntityStreams<StreamCount>]) -> Option<u64> {
    let held: HashMap<&Identifier, HashSet<StreamKey<'_>>> = edges
        .iter()
        .filter_map(|entity| {
            let records = entity.streams.as_ref().ok()?;
            let streams = records.iter().map(|record| (&record.attribute_name, record.dataset_id.as_ref())).collect();
            Some((&entity.entity_id, streams))
        })
        .collect();
    counts
        .iter()
        .filter_map(|entity| {
            let streams = held.get(&entity.entity_id)?;
            entity
                .streams
                .as_ref()
                .ok()?
                .iter()
                .filter(|count| streams.contains(&(&count.attribute_name, count.dataset_id.as_ref())))
                .map(|count| count.count)
                .min()
        })
        .min()
}

/// One attribute stream of an Entity: its attribute and its `datasetId`.
type StreamKey<'a> = (&'a AttributeName, Option<&'a Identifier>);

/// Each of `emptied`'s attributes with the family of the first instance its
/// page holds: that of the first of its streams in `openings`, which come in
/// the order the history is handed over.
///
/// # Errors
///
/// Returns [`TemporalInvariant::UnopenedStream`] when no stream of an
/// attribute has a first instance.
pub(crate) fn emptied_families(emptied: Vec<AttributeName>, openings: &[StreamOpening]) -> Result<Vec<(AttributeName, AttributeType)>, TemporalError> {
    emptied
        .into_iter()
        .map(|name| {
            let family = openings
                .iter()
                .find(|opening| opening.attribute_name == name)
                .map(|opening| opening.family)
                .ok_or(TemporalInvariant::UnopenedStream)?;
            Ok((name, family))
        })
        .collect()
}
