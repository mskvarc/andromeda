//! The temporal query for the latest instance each stream holds in the window
//! of another (clause 5.7.4).
//!
//! What a holder has in the window is asked of it with standard parameters
//! alone: `lastN=1`, which Table 6.18.3.2-1 applies "per Attribute, per
//! Entity", keeps every Entity the query selects and one instance of each of
//! its Attributes.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use std::num::NonZeroU32;

impl TemporalQueryParameters {
    /// This query asking for the latest instance of every Attribute in its
    /// window, in the normalized representation. It selects the entities this
    /// one selects.
    #[must_use]
    pub fn latest_in_window(&self) -> TemporalQueryParameters {
        // clone: the client's query is still answered in the representation it asks for
        let mut latest = self.clone();
        latest.format = None;
        latest.options = None;
        latest.aggr_methods = None;
        latest.aggr_period_duration = None;
        latest.aggr_group_by = None;
        latest.last_n = Some(NonZeroU32::MIN);
        latest
    }

    /// This query asking for the latest instance of each Attribute it lists,
    /// whatever its dataset: which of the entities it selects hold one in its
    /// window.
    #[must_use]
    pub fn latest_listed_in_window(&self) -> TemporalQueryParameters {
        let mut latest = self.latest_in_window();
        latest.dataset_id = None;
        latest
    }

    /// This query asking for the latest instances of the dataset `dataset` alone.
    #[must_use]
    pub fn latest_in_dataset(&self, dataset: Identifier) -> TemporalQueryParameters {
        let mut latest = self.latest_in_window();
        latest.dataset_id = Some(vec![DatasetSelector::Id(dataset)]);
        latest
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::temporal_format::TemporalFormat;
    use pct::form;
    use std::num::NonZeroU32;

    fn query(raw: &str) -> TemporalQueryParameters {
        form::from_str(raw).expect("a valid temporal query")
    }

    #[test]
    fn the_latest_instances_are_asked_for_normalized_and_one_a_stream() {
        for representation in ["format=aggregatedValues", "options=aggregatedValues"] {
            let client = query(&format!(
                "type=Room&timerel=after&timeAt=2026-11-06T00:00:00Z&{representation}&aggrMethods=avg&aggrPeriodDuration=PT1H&lastN=5"
            ));
            let latest = client.latest_in_window();
            pretty_assertions::assert_eq!(latest.selected_format(), TemporalFormat::Normalized, "{representation}");
            pretty_assertions::assert_eq!(latest.last_n, NonZeroU32::new(1), "{representation}");
            assert!(latest.aggr_methods.is_none() && latest.aggr_period_duration.is_none(), "{representation}");
        }
    }

    #[test]
    fn the_latest_instances_are_asked_for_in_one_dataset_in_place_of_the_named_ones() {
        let client = query("type=Room&datasetId=urn:ds:a,@none&attrs=level&timerel=after&timeAt=2026-11-06T00:00:00Z&lastN=5");
        let latest = client.latest_in_dataset("urn:ds:b".parse().expect("an identifier"));
        pretty_assertions::assert_eq!(latest.dataset_id, query("datasetId=urn:ds:b").dataset_id);
        pretty_assertions::assert_eq!(latest.attrs, client.attrs);
        pretty_assertions::assert_eq!(latest.last_n, NonZeroU32::new(1));
    }

    #[test]
    fn the_latest_instances_are_of_the_entities_and_window_the_query_selects() {
        let client = query("type=Room&idPattern=Room&q=level%3E2&attrs=level&timerel=after&timeAt=2026-11-06T00:00:00Z&format=aggregatedValues");
        let latest = client.latest_in_window();
        pretty_assertions::assert_eq!(latest.entity_type, client.entity_type);
        pretty_assertions::assert_eq!(latest.attrs, client.attrs);
        pretty_assertions::assert_eq!(latest.q, client.q);
        assert!(latest.id_pattern.is_some());
        pretty_assertions::assert_eq!((latest.timerel, latest.time_at), (client.timerel, client.time_at));
    }

    /// Clause 5.7.4.4: an instance of a listed Attribute selects its Entity
    /// whatever its dataset, and the `datasetId`s keep theirs afterwards.
    #[test]
    fn the_latest_listed_instances_are_asked_for_in_every_dataset() {
        let client = query("type=Room&attrs=level&datasetId=@none&timerel=after&timeAt=2026-11-06T00:00:00Z&format=temporalValues&lastN=5");
        let latest = client.latest_listed_in_window();
        pretty_assertions::assert_eq!(latest.attrs, client.attrs);
        pretty_assertions::assert_eq!((latest.dataset_id, latest.last_n), (None, NonZeroU32::new(1)));
    }
}
