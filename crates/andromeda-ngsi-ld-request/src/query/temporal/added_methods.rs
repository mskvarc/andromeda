//! The aggregated temporal query that asks for more aggregation methods than
//! its client did (clause 4.5.19).

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;

impl TemporalQueryParameters {
    /// This query asking for `methods` after its own aggregation methods.
    #[must_use]
    pub fn asking_also(&self, methods: &[AggrMethod]) -> TemporalQueryParameters {
        // clone: the client's query is still answered with the methods it asks for
        let mut asking = self.clone();
        asking.aggr_methods.get_or_insert_default().extend_from_slice(methods);
        asking
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use pct::form;

    #[test]
    fn the_added_methods_follow_the_ones_of_the_client() {
        for (query, methods) in [
            ("aggrMethods=avg,max", vec![AggrMethod::Avg, AggrMethod::Max, AggrMethod::TotalCount]),
            ("type=Room", vec![AggrMethod::TotalCount]),
        ] {
            let client: TemporalQueryParameters = form::from_str(query).expect("a valid temporal query");
            pretty_assertions::assert_eq!(client.asking_also(&[AggrMethod::TotalCount]).aggr_methods, Some(methods), "{query}");
        }
    }
}
