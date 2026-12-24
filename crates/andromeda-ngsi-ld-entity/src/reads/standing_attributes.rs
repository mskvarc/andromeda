//! The Attributes an answer holds of an entity whose instances it narrows.
//!
//! An instance is answered while it is valid (clause 4.22) and in a dataset the
//! request names (clause 4.5.5). An Attribute without an instance that is both
//! "shall not be returned with the Entity" (clauses 5.7.1.4 and 5.7.2.4).

use crate::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::dataset_selector::DatasetFilter;
use chrono::{DateTime, Utc};

impl EntityState {
    /// The names of the attributes with an instance in `datasets` that is
    /// still valid at `at`, in stored order.
    pub fn standing_attributes_in<'s>(&'s self, datasets: &'s DatasetFilter, at: DateTime<Utc>) -> impl Iterator<Item = &'s AttributeName> {
        self.attributes()
            .iter()
            .filter(move |(_, instances)| {
                instances
                    .iter()
                    .any(|(dataset_id, instance)| datasets.selects(dataset_id) && !instance.expired_at(at))
            })
            .map(|(name, _)| name)
    }
}

#[cfg(test)]
mod tests {
    use crate::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, time::date_time::NgsiLdDateTime};
    use andromeda_ngsi_ld_query::dataset_selector::{DatasetFilter, DatasetSelector};
    use sonic_rs::{Value, json};

    /// A Property of the dataset `dataset`, valid until `expires_at`.
    fn property(dataset: Option<&str>, expires_at: Option<&str>) -> Value {
        let mut instance = json!({
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 1}]
        });
        if let Some(dataset) = dataset {
            instance["https://uri.etsi.org/ngsi-ld/datasetId"] = json!([{"@id": dataset}]);
        }
        if let Some(expires_at) = expires_at {
            instance["https://uri.etsi.org/ngsi-ld/expiresAt"] = json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires_at}]);
        }
        instance
    }

    /// The instance that is valid and the one in the named dataset have to be
    /// the same one: `mixed` holds an expired instance of the dataset beside a
    /// valid default one.
    #[test]
    fn an_attribute_stands_in_a_dataset_through_a_valid_instance_of_it() {
        let dataset = "urn:ngsi-ld:Dataset:a";
        let past = "2020-01-01T00:00:00Z";
        let document = json!([{
            "@id": "urn:ngsi-ld:Vehicle:1",
            "@type": ["https://example.com/Vehicle"],
            "https://example.com/default": [property(None, None)],
            "https://example.com/expired": [property(None, Some(past))],
            "https://example.com/mixed": [property(None, None), property(Some(dataset), Some(past))],
            "https://example.com/named": [property(Some(dataset), None)]
        }]);
        let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes");
        let at = "2026-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("instant parses").get();
        for (selectors, standing) in [
            (
                Vec::new(),
                vec!["https://example.com/default", "https://example.com/mixed", "https://example.com/named"],
            ),
            (vec![dataset], vec!["https://example.com/named"]),
            (vec!["@none"], vec!["https://example.com/default", "https://example.com/mixed"]),
        ] {
            let selectors: Vec<DatasetSelector> = selectors.into_iter().map(|raw| raw.parse().expect("valid selector")).collect();
            let datasets = DatasetFilter::from_selectors(&selectors);
            let mut names: Vec<&str> = state.standing_attributes_in(&datasets, at).map(AttributeName::as_str).collect();
            names.sort_unstable();
            pretty_assertions::assert_eq!(names, standing, "{selectors:?}");
        }
    }
}
