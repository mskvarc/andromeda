//! The temporal query for the range the instances of some Attributes of
//! another lie in (clauses 4.5.19.1 and 5.7.4).
//!
//! `lastN=1` answers where the instances of a holder end, and no parameter
//! where they start. An aggregate without `aggrPeriodDuration` is of one period
//! "spanning the whole time range specified by the temporal query", and a holder
//! writes that period beside every value. `totalCount` has a value for every
//! data type (Tables 4.5.19.1-1 to 4.5.19.1-3), so a holder asked to count the
//! instances says where they start and end, and has nothing to refuse.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, identifier::Identifier};

impl TemporalQueryParameters {
    /// This aggregated query counting the instances of `attributes` alone, of
    /// the `entities` its selection has already matched. `pick` and `omit`
    /// leave nothing more to take away from them.
    #[must_use]
    pub fn counting_in_window(&self, attributes: Vec<AttributeName>, entities: Vec<Identifier>) -> TemporalQueryParameters {
        // clone: the client's query is still answered with the methods and members it asks for
        let mut counting = self.clone();
        counting.aggr_methods = Some(vec![AggrMethod::TotalCount]);
        counting.attrs = Some(attributes);
        counting.pick = None;
        counting.omit = None;
        counting.select_only(entities);
        counting
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat};

    /// The instances counted are the ones the client's query aggregates: its
    /// window, filters, datasets and `lastN` stay.
    #[test]
    fn the_instances_of_the_listed_attributes_are_counted_as_the_query_aggregates_them() {
        let client: TemporalQueryParameters = serde_urlencoded::from_str(
            "type=Room&pick=id,level&omit=name&q=level%3E2&datasetId=@none&lastN=5&timerel=before&timeAt=2026-11-06T00:00:00Z&format=aggregatedValues&aggrMethods=avg,max",
        )
        .expect("a valid temporal query");
        let room: Identifier = "urn:ngsi-ld:Room:1".parse().expect("a valid identifier");
        let counting = client.counting_in_window(vec!["level".parse().expect("a valid name")], vec![room.clone()]);
        pretty_assertions::assert_eq!(counting.selected_format(), TemporalFormat::AggregatedValues);
        pretty_assertions::assert_eq!(counting.aggr_methods, Some(vec![AggrMethod::TotalCount]));
        pretty_assertions::assert_eq!(counting.attrs, Some(vec!["level".parse().expect("a valid name")]));
        pretty_assertions::assert_eq!(counting.id, Some(vec![room]));
        assert!(counting.pick.is_none() && counting.omit.is_none());
        pretty_assertions::assert_eq!(
            (counting.timerel, counting.time_at, counting.last_n),
            (client.timerel, client.time_at, client.last_n)
        );
        pretty_assertions::assert_eq!((counting.q, counting.dataset_id), (client.q, client.dataset_id));
    }
}
