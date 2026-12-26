//! The temporal query for what a holder makes of aggregating some Attributes of
//! another (clause 5.7.4.4).
//!
//! A holder refuses an aggregate over an Attribute it never recorded, whichever
//! of its entities the query selects. Asked for the Attribute alone, with one
//! method that reads its values, it says whether it did.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName};

impl TemporalQueryParameters {
    /// This aggregated query asking for `method` over the instances of
    /// `attributes` alone, as one period that no key groups. It selects entities,
    /// datasets and instants as this one does.
    #[must_use]
    pub fn judging_attributes(&self, attributes: Vec<AttributeName>, method: AggrMethod) -> TemporalQueryParameters {
        // clone: the client's query is still answered with the methods and members it asks for
        let mut judging = self.clone();
        judging.aggr_methods = Some(vec![method]);
        judging.aggr_period_duration = None;
        judging.aggr_group_by = None;
        judging.attrs = Some(attributes);
        judging.pick = None;
        judging.omit = None;
        judging
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use pct::form;
    use pretty_assertions::assert_eq;

    /// What decides whether a holder recorded them is neither how the client's
    /// aggregates are divided nor which of them it asks for.
    #[test]
    fn the_attributes_are_judged_by_one_period_of_one_method() {
        let client: TemporalQueryParameters = form::from_str(
            "type=Room&pick=id,level&q=level%3E2&datasetId=@none&timerel=before&timeAt=2026-11-06T00:00:00Z&format=groupedValues&aggrMethods=totalCount,max&aggrPeriodDuration=PT1H&aggrGroupBy=kind",
        )
        .expect("a valid temporal query");
        let judging = client.judging_attributes(vec!["level".parse().expect("a valid name")], AggrMethod::Max);
        assert_eq!(judging.aggr_methods, Some(vec![AggrMethod::Max]));
        assert_eq!(judging.attrs, Some(vec!["level".parse().expect("a valid name")]));
        assert!(judging.pick.is_none() && judging.aggr_period_duration.is_none() && judging.aggr_group_by.is_none());
        assert_eq!((judging.timerel, judging.time_at), (client.timerel, client.time_at));
        assert_eq!((judging.q, judging.dataset_id), (client.q, client.dataset_id));
    }
}
