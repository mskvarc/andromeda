//! What clause 5.7.2.4 leaves of a query to its merged entities when they may
//! be split over several holders.
//!
//! The filter conditions, the geoquery, the Scope query and the Attribute list
//! are applied to the merged entities, over the instances of every dataset, and
//! the `datasetId`s keep theirs only then. A query with none of the four reads
//! no instance of another dataset, so each holder keeps those of its own part.

use crate::query::entity::parameters::EntityQueryParameters;

impl EntityQueryParameters {
    /// Whether a step applied to the merged entities reads the instances of
    /// every dataset: a filter, or the Attribute list, which an instance of any
    /// dataset selects an entity by.
    #[must_use]
    pub fn selects_over_every_dataset(&self) -> bool {
        self.q.is_some() || self.geo.0.is_some() || self.scope_q.is_some() || self.attrs.as_deref().is_some_and(|names| !names.is_empty())
    }

    /// This query without its `datasetId`s: what a holder is asked in its place
    /// when the merged entities have to show what it has in every dataset.
    #[must_use]
    pub fn over_every_dataset(&self) -> EntityQueryParameters {
        EntityQueryParameters {
            dataset_id: None,
            // clone: the client's query still narrows the merged entities
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::query::entity::parameters::EntityQueryParameters;
    use pct::form;

    #[test]
    fn a_filter_or_an_attribute_list_reads_the_instances_of_every_dataset() {
        for (raw, every_dataset) in [
            ("type=Vehicle&datasetId=@none", false),
            ("pick=speed&datasetId=@none", false),
            ("q=speed%3E50", true),
            ("georel=near%3BmaxDistance%3D%3D3000&geometry=Point&coordinates=%5B-3.7%2C40.4%5D", true),
            ("scopeQ=/Madrid", true),
            ("attrs=speed", true),
        ] {
            let params: EntityQueryParameters = form::from_str(raw).expect("a valid entity query");
            pretty_assertions::assert_eq!(params.selects_over_every_dataset(), every_dataset, "{raw}");
        }
    }
}
