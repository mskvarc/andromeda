//! The aggregated temporal query that also counts the instances of every
//! period (clause 4.5.19).
//!
//! A holder answers no element for a period its method obtains no value for,
//! and nothing says that the period held instances. `totalCount` is defined
//! for every data type (Tables 4.5.19.1-1 to 4.5.19.1-3) and counts them, so
//! beside it a missing value shows.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;

impl TemporalQueryParameters {
    /// This query asking for `totalCount` after its own aggregation methods.
    #[must_use]
    pub fn counting_instances(&self) -> TemporalQueryParameters {
        // clone: the client's query is still answered with the methods it asks for
        let mut counting = self.clone();
        let methods = counting.aggr_methods.get_or_insert_default();
        if !methods.contains(&AggrMethod::TotalCount) {
            methods.push(AggrMethod::TotalCount);
        }
        counting
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;

    #[test]
    fn the_count_joins_the_methods_once() {
        for (query, methods) in [
            ("aggrMethods=avg,max", vec![AggrMethod::Avg, AggrMethod::Max, AggrMethod::TotalCount]),
            ("aggrMethods=totalCount,avg", vec![AggrMethod::TotalCount, AggrMethod::Avg]),
        ] {
            let client: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
            pretty_assertions::assert_eq!(client.counting_instances().aggr_methods, Some(methods), "{query}");
        }
    }
}
