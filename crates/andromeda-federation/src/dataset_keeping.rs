//! Who keeps the instances of the datasets a temporal query names (clause
//! 5.7.4.4).
//!
//! Step S8 keeps them once the entities are selected, and the filters and the
//! `attrs` list select over the instances of every dataset. A source of a split
//! query is told neither, so it cannot tell which instances of another dataset
//! select an entity. A filter reads the values of all of them, so the sources
//! answer every dataset and this broker keeps the named ones of the merge. The
//! list reads only whether an attribute has an instance in the window, which the
//! latest one of any dataset says: each source keeps the named datasets itself,
//! and is asked once more for what the list selects by.

use crate::split_entities::SplitEntities;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
use std::borrow::Cow;

/// Who keeps the instances of the named datasets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetKeeping {
    /// Each source, of its own part: nothing here reads the others.
    Sources,
    /// This broker, once a filter was applied to the instances of every
    /// dataset.
    Merge,
    /// Each source, and the `attrs` list selects by the latest instances they
    /// are asked for apart.
    SourcesBesideSelection,
}

impl DatasetKeeping {
    /// Who keeps them for `params`, whose sources are asked under `split`.
    #[must_use]
    pub fn of(params: &TemporalQueryParameters, split: SplitEntities) -> DatasetKeeping {
        match split {
            SplitEntities::Split if params.names_datasets() && params.filters_merged_entities() => DatasetKeeping::Merge,
            SplitEntities::Split if params.names_datasets() && params.selects_over_every_dataset() => DatasetKeeping::SourcesBesideSelection,
            SplitEntities::Split | SplitEntities::Complete => DatasetKeeping::Sources,
        }
    }

    /// `params` as the sources are asked for them. Without the list, which a
    /// split query is forwarded without all the same, nothing withholds the
    /// `datasetId`s.
    #[must_use]
    pub fn asked(self, params: Cow<'_, TemporalQueryParameters>) -> Cow<'_, TemporalQueryParameters> {
        match self {
            DatasetKeeping::Sources | DatasetKeeping::Merge => params,
            DatasetKeeping::SourcesBesideSelection => Cow::Owned(params.without_attribute_list()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{dataset_keeping::DatasetKeeping, split_entities::SplitEntities};
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pretty_assertions::assert_eq;
    use std::borrow::Cow;

    /// Clause 5.7.4.4 keeps the named datasets after the filters and the list
    /// were applied. A filter reads the values of every dataset, and the list
    /// whether one holds an instance, whatever the representation.
    #[test]
    fn the_sources_keep_the_datasets_unless_a_filter_reads_the_others() {
        for (raw, split) in [
            ("datasetId=@none", DatasetKeeping::Sources),
            ("datasetId=@none&lastN=2", DatasetKeeping::Sources),
            ("attrs=speed&lastN=2", DatasetKeeping::Sources),
            ("attrs=speed&datasetId=@none", DatasetKeeping::SourcesBesideSelection),
            ("attrs=speed&datasetId=@none&lastN=2", DatasetKeeping::SourcesBesideSelection),
            ("attrs=speed&datasetId=@none&q=speed%3E1", DatasetKeeping::Merge),
            ("datasetId=@none&q=speed%3E1&lastN=2", DatasetKeeping::Merge),
            ("format=aggregatedValues&attrs=speed&datasetId=@none", DatasetKeeping::SourcesBesideSelection),
            ("format=aggregatedValues&attrs=speed&datasetId=@none&scopeQ=/Madrid", DatasetKeeping::Merge),
            ("format=aggregatedValues&datasetId=@none", DatasetKeeping::Sources),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
            assert_eq!(DatasetKeeping::of(&params, SplitEntities::Split), split, "{raw}");
            assert_eq!(DatasetKeeping::of(&params, SplitEntities::Complete), DatasetKeeping::Sources, "{raw}");
        }
    }

    #[test]
    fn a_source_that_keeps_the_datasets_is_asked_without_the_list() {
        let params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=speed&datasetId=@none&lastN=2").expect("a valid temporal query");
        for (keeping, told) in [
            (DatasetKeeping::Sources, true),
            (DatasetKeeping::Merge, true),
            (DatasetKeeping::SourcesBesideSelection, false),
        ] {
            let asked = keeping.asked(Cow::Borrowed(&params));
            assert_eq!(asked.attrs.is_some(), told, "{keeping:?}");
            assert_eq!((&asked.dataset_id, asked.last_n), (&params.dataset_id, params.last_n), "{keeping:?}");
        }
    }
}
