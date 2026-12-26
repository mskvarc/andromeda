//! What clause 5.7.4.4 leaves of a temporal query to its merged entities when
//! they may be split over several holders.
//!
//! The values filter, the geoquery, the Scope query and the Attribute list are
//! applied to the merged entities (sets S5 to S7), over the instances of every
//! dataset, and the `datasetId`s keep theirs only then (S8). A query with none
//! of the four has S7 equal to S4: each holder then keeps the instances of the
//! named datasets of its own part, and no step reads what it leaves out.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_ngsi_ld_query::temporal::emptied_entity::EmptiedEntity;

impl TemporalQueryParameters {
    /// Whether the query carries a values filter, a geoquery or a Scope query,
    /// each of which decides an entity over its merged instances.
    #[must_use]
    pub const fn filters_merged_entities(&self) -> bool {
        self.q.is_some() || self.geo.0.is_some() || self.scope_q.is_some()
    }

    /// Whether a step applied to the merged entities reads the instances of
    /// every dataset: a filter, or the Attribute list, which an instance of any
    /// dataset selects an entity by.
    #[must_use]
    pub fn selects_over_every_dataset(&self) -> bool {
        self.filters_merged_entities() || self.attrs.as_deref().is_some_and(|names| !names.is_empty())
    }

    /// Whether the query names the datasets whose instances it answers.
    #[must_use]
    pub fn names_datasets(&self) -> bool {
        self.dataset_id.as_deref().is_some_and(|named| !named.is_empty())
    }

    /// Whether a source that applies the whole query to its own part leaves
    /// instances of the window out of its answer.
    #[must_use]
    pub fn leaves_out_instances(&self) -> bool {
        self.names_datasets() || self.selects_over_every_dataset()
    }

    /// Whether the part of an entity a holder answers the query with may lack a
    /// version of an instance that the merge settles another holder's version by.
    ///
    /// The `datasetId`s and `lastN` keep instances of the merged entity (clauses
    /// 5.7.3.4 and 5.7.4.4), and a holder applies them to its own part. The last n
    /// on `observedAt` lack none that matters: the later version is the one observed
    /// later, and where a holder has n observed after its own, the earlier version
    /// of another holder is none of the last n either.
    #[must_use]
    pub fn withholds_versions(&self) -> bool {
        self.names_datasets() || (self.last_n.is_some() && self.timeproperty_or_default() != TimeProp::Observed)
    }

    /// Whether the query has a filter that keeps instances by what they hold: `q` or
    /// the geoquery (clause 5.7.4.4).
    #[must_use]
    pub const fn filters_instances(&self) -> bool {
        self.q.is_some() || self.geo.0.is_some()
    }

    /// What an entity stands for that a holder answers the query with and gives
    /// no instance of, the holder having applied to its own part all of the
    /// query but `pick` and `omit`, which this broker applies to every part.
    #[must_use]
    pub fn emptied_entity(&self) -> EmptiedEntity {
        EmptiedEntity::narrowed_by(self.q.as_ref(), self.geo.0.as_ref(), self.dataset_id.as_deref().unwrap_or_default())
    }

    /// This query without its Attribute list: what a source is asked in its
    /// place when the list selects by instances asked for apart.
    #[must_use]
    pub fn without_attribute_list(&self) -> TemporalQueryParameters {
        // clone: the client's query still selects and reduces the merged entities
        let mut asked = self.clone();
        asked.attrs = None;
        asked
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_query::temporal::emptied_entity::EmptiedEntity;
    use pct::form;
    use pretty_assertions::assert_eq;

    fn query(raw: &str) -> TemporalQueryParameters {
        form::from_str(raw).expect("a valid temporal query")
    }

    /// Clause 5.7.4.4: "If no values filter query is provided, then S5 is
    /// equal to S4", and likewise for the geoquery and the Scope query, and
    /// step S8 keeps instances of the entities they leave.
    #[test]
    fn a_filter_or_an_attribute_list_reads_the_instances_of_every_dataset() {
        for (raw, filters, every_dataset) in [
            ("type=Vehicle", false, false),
            ("q=speed%3E50", true, true),
            ("georel=near%3BmaxDistance%3D%3D3000&geometry=Point&coordinates=%5B-3.7%2C40.4%5D", true, true),
            ("scopeQ=/Madrid", true, true),
            ("attrs=speed&lastN=2", false, true),
            ("datasetId=urn:ngsi-ld:Dataset:a&lastN=2", false, false),
            ("datasetId=@none&attrs=speed", false, true),
        ] {
            let params = query(raw);
            assert_eq!(
                (params.filters_merged_entities(), params.selects_over_every_dataset()),
                (filters, every_dataset),
                "{raw}"
            );
            assert!(params.without_attribute_list().attrs.is_none(), "{raw}");
        }
        assert!(query("datasetId=@none").names_datasets() && !query("attrs=speed").names_datasets());
        assert!(query("datasetId=@none").leaves_out_instances() && query("attrs=speed").leaves_out_instances());
        assert!(!query("type=Vehicle").leaves_out_instances());
    }

    /// Clause 4.5.5.3 orders the versions of an instance by `observedAt`, so the last
    /// n on another Temporal Property can leave out the one that stands.
    #[test]
    fn a_dataset_or_the_last_n_on_another_property_withholds_a_version() {
        for (raw, withholds) in [
            ("type=Vehicle", false),
            ("q=speed%3E50", false),
            ("datasetId=@none", true),
            ("lastN=2", false),
            ("lastN=2&timeproperty=observedAt", false),
            ("lastN=2&timeproperty=modifiedAt", true),
            ("timeproperty=modifiedAt", false),
        ] {
            assert_eq!(query(raw).withholds_versions(), withholds, "{raw}");
        }
    }

    /// Clause 5.7.4.4: the last step keeps the instances "which meet the
    /// temporal, query and geoquery restrictions" and step S8 those of the named
    /// datasets. The Scope query and the list select entities, and a holder is
    /// not told of the projection.
    #[test]
    fn a_filter_or_a_dataset_may_leave_a_selected_entity_no_instance() {
        for (raw, emptied) in [
            ("type=Vehicle", EmptiedEntity::LeftOut),
            ("attrs=speed", EmptiedEntity::LeftOut),
            ("scopeQ=/Madrid", EmptiedEntity::LeftOut),
            ("pick=id,type,speed", EmptiedEntity::LeftOut),
            ("q=speed%3E50;speed%3C60", EmptiedEntity::Answered),
            (
                "georel=near%3BmaxDistance%3D%3D3000&geometry=Point&coordinates=%5B-3.7%2C40.4%5D",
                EmptiedEntity::Answered,
            ),
            ("datasetId=@none", EmptiedEntity::Answered),
            ("attrs=speed&q=speed%3E50&omit=speed", EmptiedEntity::Answered),
        ] {
            assert_eq!(query(raw).emptied_entity(), emptied, "{raw}");
        }
    }
}
