//! The attributes whose value in effect keys the groups of an aggregate
//! (temporal aggregation grouping extension), and the queries a holder is asked
//! for their instances with.
//!
//! An aggregated instance falls under the value the key attribute held at its
//! instant: the latest one placed not after it. The instances that decide it
//! are those of the window and the last one before it. A holder is asked for
//! them with standard parameters alone (clause 5.7.4), so it needs no extension
//! of its own, and as they are: a value is in effect whatever the filters, the
//! `datasetId`s and the projection of the query keep of the aggregated ones.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{name_stage::Written, temporal::grouping::aggregation_grouping::AggregationGrouping};

impl TemporalQueryParameters {
    /// The attributes `aggrGroupBy` keys by the value in effect of, each once,
    /// as the client wrote them; none for a query of another representation.
    #[must_use]
    pub fn value_key_attributes(&self) -> Vec<AttributeName> {
        if !self.parse_format().is_ok_and(|format| format.is_grouped()) {
            return Vec::new();
        }
        let Some(Ok(grouping)) = self.aggr_group_by.as_deref().map(str::parse::<AggregationGrouping<Written>>) else {
            return Vec::new();
        };
        let mut attributes: Vec<AttributeName> = Vec::new();
        for path in grouping.value_keys() {
            if !attributes.contains(&path.attribute) {
                attributes.push(path.attribute.clone()); // clone: the names outlive the grouping parsed to read them
            }
        }
        attributes
    }

    /// The query for every instance of `attributes` in the window of this one,
    /// of the `entities` its selection has already matched.
    #[must_use]
    pub fn key_instances_in_window(&self, attributes: &[AttributeName], entities: Vec<Identifier>) -> TemporalQueryParameters {
        let window = TemporalQueryParameters::builder()
            .timerel(self.timerel)
            .time_at(self.time_at)
            .end_time_at(self.end_time_at)
            .timeproperty(self.timeproperty)
            .build();
        self.asking_keys(window, attributes, entities)
    }

    /// The query for the instance of each of `attributes` in effect when the
    /// window of this one opens, of the `entities` its selection has already
    /// matched; `None` when nothing placed before the window can be.
    #[must_use]
    pub fn key_instances_before_window(&self, attributes: &[AttributeName], entities: Vec<Identifier>) -> Option<TemporalQueryParameters> {
        let start = self.window().ok().and_then(|window| window.in_effect_start())?;
        let latest = TemporalQueryParameters::latest_before(start, self.timeproperty_or_default());
        Some(self.asking_keys(latest, attributes, entities))
    }

    /// `asking` for `attributes` of `entities`, under the entity selection and
    /// the context source filter of this query.
    fn asking_keys(&self, mut asking: TemporalQueryParameters, attributes: &[AttributeName], entities: Vec<Identifier>) -> TemporalQueryParameters {
        asking.entity_type.clone_from(&self.entity_type);
        asking.id_pattern.clone_from(&self.id_pattern);
        asking.entity_selectors.clone_from(&self.entity_selectors);
        asking.csf.clone_from(&self.csf);
        asking.attrs = Some(attributes.to_vec());
        asking.select_only(entities);
        asking
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::rendering::instant_text, time_rel::TimeRel};
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    const WINDOW: &str = "timerel=between&timeAt=2026-11-06T08:00:00Z&endTimeAt=2026-11-06T12:00:00Z";

    fn query(raw: &str) -> TemporalQueryParameters {
        serde_urlencoded::from_str(raw).expect("a valid temporal query")
    }

    fn truck() -> Identifier {
        "urn:ngsi-ld:Truck:1".parse().expect("a valid identifier")
    }

    #[test]
    fn only_a_value_key_of_the_grouped_representation_names_an_attribute() {
        for (raw, named) in [
            ("format=groupedValues&aggrGroupBy=zone,unitCode,driver,zone", vec!["zone", "driver"]),
            ("format=groupedValues&aggrGroupBy=observedAt;month,type", vec![]),
            ("format=groupedValues", vec![]),
            ("format=aggregatedValues&aggrGroupBy=zone", vec![]),
        ] {
            let attributes: Vec<String> = query(raw).value_key_attributes().iter().map(ToString::to_string).collect();
            assert_eq!(attributes, named, "{raw}");
        }
    }

    /// The key is read whatever the query keeps of the aggregated instances, so
    /// nothing but the selection, the window and the context source filter of
    /// the client's query is asked.
    #[test]
    fn the_instances_of_a_key_are_asked_for_without_the_filters_of_the_query() {
        let client = query(&format!(
            "type=Truck&attrs=speed&q=speed%3E5&scopeQ=/x&datasetId=urn:ngsi-ld:Dataset:a&lang=en&csf=region==1&{WINDOW}\
             &format=groupedValues&aggrMethods=avg&aggrPeriodDuration=PT1H&aggrGroupBy=zone"
        ));
        let keys = client.value_key_attributes();
        let inside = client.key_instances_in_window(&keys, vec![truck()]);
        let before = client.key_instances_before_window(&keys, vec![truck()]).expect("the window has a start");
        for asked in [&inside, &before] {
            assert_eq!(asked.attrs.as_deref(), Some(keys.as_slice()));
            assert_eq!(asked.id, Some(vec![truck()]));
            assert_eq!((&asked.entity_type, &asked.csf), (&client.entity_type, &client.csf));
            assert!(asked.q.is_none() && asked.scope_q.is_none() && asked.dataset_id.is_none() && asked.lang.is_none());
            assert!(asked.format.is_none() && asked.aggr_methods.is_none() && asked.aggr_group_by.is_none());
        }
        assert_eq!(
            (inside.timerel, inside.time_at, inside.end_time_at),
            (client.timerel, client.time_at, client.end_time_at)
        );
        assert_eq!(inside.last_n, None);
        assert_eq!((before.timerel, before.last_n), (Some(TimeRel::Before), Some(NonZeroU32::MIN)));
        assert_eq!(before.time_at.map(instant_text).as_deref(), Some("2026-11-06T08:00:00Z"));
    }

    #[test]
    fn a_window_without_a_start_has_no_key_before_it() {
        let client = query("type=Truck&timerel=before&timeAt=2026-11-06T12:00:00Z&format=groupedValues&aggrGroupBy=zone");
        assert!(client.key_instances_before_window(&client.value_key_attributes(), vec![truck()]).is_none());
    }
}
