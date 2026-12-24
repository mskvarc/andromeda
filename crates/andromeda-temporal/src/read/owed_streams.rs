//! What a page read backwards leaves owed of its `lastN`, stream by stream (clauses
//! 5.7.3.4 and 6.3.10).
//!
//! The store reads every stream to one page size. A stream an earlier page left a
//! smaller rest keeps that many of its latest instances and is whole with them, so
//! neither the cut of the page nor the request that continues it waits for one that
//! has had its `lastN`. An aggregate can't be shortened once it is computed, so the
//! streams owed different numbers of instances are aggregated apart.

use crate::{error::TemporalError, temporal_invariant::TemporalInvariant};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{StreamExtent, TemporalHistoryRow, aggregation_row::TemporalAggregationRow};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_selection::InstanceSelection,
        owed_instances::{CountedInstances, OwedAttribute, OwedInstances},
    },
};
use andromeda_ngsi_ld_render::temporal::page_cut::PageCut;
use indexmap::IndexMap;
use iri_rs::IriBuf;
use std::{collections::HashMap, num::NonZeroU32};

/// One attribute stream: an attribute and the `datasetId` of its instances.
type StreamKey<'a> = (&'a AttributeName, Option<&'a Identifier>);

/// The stream of `row`, `None` for the Scope history, which `lastN` doesn't count.
fn stream_of(row: &TemporalHistoryRow) -> Option<StreamKey<'_>> {
    (!row.attribute_name.is_scope()).then_some((&row.attribute_name, row.dataset_id.as_ref()))
}

/// The instances of `rows`, a page in rendering order, that `owed` asks for: the
/// latest of each stream up to its count, the Scope history whole. A stream that has
/// them all is one the page holds whole.
pub(crate) fn owed_rows(mut rows: Vec<TemporalHistoryRow>, owed: &OwedInstances) -> Vec<TemporalHistoryRow> {
    let mut taken: HashMap<StreamKey<'_>, u32> = HashMap::new();
    let mut kept: Vec<Option<StreamExtent>> = rows
        .iter()
        .rev()
        .map(|row| {
            let Some(stream) = stream_of(row) else {
                return Some(row.stream_extent);
            };
            let count = taken.entry(stream).or_default();
            *count = count.saturating_add(1);
            (*count <= owed.of_dataset(stream.0, stream.1)).then_some(row.stream_extent)
        })
        .collect();
    kept.reverse();
    for (row, extent) in rows.iter().zip(&mut kept) {
        let satisfied = stream_of(row).is_some_and(|stream| taken.get(&stream).is_some_and(|count| *count >= owed.of_dataset(stream.0, stream.1)));
        if let (true, Some(extent)) = (satisfied, extent) {
            *extent = StreamExtent::Whole;
        }
    }
    let mut kept = kept.into_iter();
    rows.retain_mut(|row| {
        let extent = kept.next().flatten();
        if let Some(extent) = extent {
            row.stream_extent = extent;
        }
        extent.is_some()
    });
    rows
}

/// What one row of a page holds of its stream.
struct ReadPart<'a> {
    /// The stream.
    stream: StreamKey<'a>,
    /// How many instances the row is of, `None` when a period doesn't say.
    instances: Option<u64>,
    /// Whether the page serves the row or leaves it past its cut.
    served: bool,
    /// Whether the stream runs on beyond what was read of it.
    extent: StreamExtent,
}

/// What a response cut at `cut` still owes the streams of the instances `rows`, read
/// for `compiled`.
pub(crate) fn owed_past_instances(rows: &[TemporalHistoryRow], cut: PageCut, compiled: &CompiledTemporalQuery) -> Option<OwedInstances> {
    let timeproperty = compiled.window.timeproperty;
    let parts = rows.iter().filter(|row| row.time_axis(timeproperty).is_some()).filter_map(|row| {
        Some(ReadPart {
            stream: stream_of(row)?,
            instances: Some(1),
            served: cut.keeps(row, timeproperty),
            extent: row.stream_extent,
        })
    });
    owed_past(parts, &compiled.instances)
}

/// What a response cut at `cut` still owes the streams of the periods `rows`,
/// aggregated for `compiled`.
pub(crate) fn owed_past_periods(rows: &[TemporalAggregationRow], cut: PageCut, compiled: &CompiledTemporalQuery) -> Option<OwedInstances> {
    let parts = rows.iter().map(|row| ReadPart {
        stream: (&row.attribute_name, row.dataset_id.as_ref()),
        instances: row.total_count.and_then(|count| u64::try_from(count).ok()),
        served: cut.keeps_period(row),
        extent: row.stream_extent,
    });
    owed_past(parts, &compiled.instances)
}

/// What a page of `parts` still owes the streams `selection` counts a `lastN` of:
/// each that holds more than the page served of it, less than it is entitled to.
/// `None` when it owes none, or a count isn't known.
fn owed_past<'a>(parts: impl Iterator<Item = ReadPart<'a>>, selection: &InstanceSelection) -> Option<OwedInstances> {
    let requested = selection.page.requested_last_n()?;
    let mut streams: IndexMap<StreamKey<'a>, (u64, bool)> = IndexMap::new();
    for ReadPart {
        stream,
        instances,
        served,
        extent,
    } in parts
    {
        let (count, runs_on) = streams.entry(stream).or_default();
        if served {
            *count = count.saturating_add(instances?);
        }
        *runs_on |= !served || extent == StreamExtent::Cut;
    }
    let owed = streams
        .into_iter()
        .filter(|(_, (_, runs_on))| *runs_on)
        .filter_map(|((attribute, dataset), (served, _))| {
            let entitled = selection.owed.as_ref().map_or(requested.get(), |owed| owed.of_dataset(attribute, dataset));
            let left = u64::from(entitled).saturating_sub(served);
            Some(OwedAttribute {
                // clone: the request that continues the page outlives its rows
                attribute: attribute.clone(),
                counted: CountedInstances::Dataset(dataset.cloned()),
                owed: NonZeroU32::new(u32::try_from(left).ok()?)?,
            })
        });
    OwedInstances::of(owed.collect())
}

/// One selection of the streams of `selection` for each number of instances they are
/// owed, beside that number; none when it lists none.
///
/// # Errors
///
/// Returns [`TemporalInvariant::AttributeNameIri`] when a listed name is no IRI.
pub(crate) fn owed_apart(selection: &InstanceSelection) -> Result<Vec<(NonZeroU32, InstanceSelection)>, TemporalError> {
    let mut apart: IndexMap<(NonZeroU32, &CountedInstances), Vec<IriBuf>> = IndexMap::new();
    for OwedAttribute { attribute, counted, owed } in selection.owed.iter().flat_map(OwedInstances::entries) {
        let iri = IriBuf::new(attribute.to_string()).map_err(TemporalInvariant::AttributeNameIri)?;
        apart.entry((*owed, counted)).or_default().push(iri);
    }
    Ok(apart
        .into_iter()
        .map(|((owed, counted), attributes)| {
            let datasets = match counted {
                CountedInstances::EveryDataset => selection.dataset_id_filter.clone(), // clone: each selection narrows datasets on its own
                CountedInstances::Dataset(None) => vec![DatasetSelector::Default],
                CountedInstances::Dataset(Some(dataset)) => vec![DatasetSelector::Id(dataset.clone())], // clone: the selection owns the dataset it names
            };
            let selected = InstanceSelection {
                attr_filter: attributes,
                dataset_id_filter: datasets,
                page: selection.page,
                owed: None,
            };
            (owed, selected)
        })
        .collect())
}

#[cfg(test)]
mod tests;
