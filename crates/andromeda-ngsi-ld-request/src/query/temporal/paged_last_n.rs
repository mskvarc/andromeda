//! The retrieval a page of a `lastN` is gathered with (clauses 5.7.3.4 and 6.3.10).
//!
//! A Context Source knows one `lastN` for every Attribute, and pages the history of
//! all it is asked for. So it is asked for the Attributes that are still owed
//! instances alone, or one that has had its `lastN` would hold every page back. How
//! many instances an aggregate is of only its `totalCount` says.

use crate::query::temporal::TemporalQueryParameters;
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName};
use andromeda_ngsi_ld_query::temporal::owed_instances::OwedInstances;

impl TemporalQueryParameters {
    /// Whether the aggregates of this retrieval have to be counted for its next page
    /// and the client doesn't ask for the count.
    #[must_use]
    pub fn counts_for_its_pages(&self) -> bool {
        let aggregated = self.parse_format().is_ok_and(|format| format.is_aggregated());
        let counted = self.aggr_methods.iter().flatten().any(|method| *method == AggrMethod::TotalCount);
        aggregated && self.last_n.is_some() && !counted
    }

    /// Ask for the `totalCount` of the aggregates where
    /// [`TemporalQueryParameters::counts_for_its_pages`] says so.
    pub(crate) fn count_for_pages(&mut self) {
        if self.counts_for_its_pages() {
            self.aggr_methods.get_or_insert_default().push(AggrMethod::TotalCount);
        }
    }

    /// Ask for the Attributes of `owed` alone, named as the client names them: a source
    /// is told the names of a request in the client's spelling.
    pub(crate) fn narrow_to_owed(&mut self, owed: &OwedInstances) {
        let attributes: Vec<AttributeName> = owed.attributes().into_iter().cloned().collect();
        self.attrs = Some(attributes);
    }
}

#[cfg(test)]
mod tests {
    use crate::query::temporal::TemporalQueryParameters;
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use pretty_assertions::assert_eq;

    /// Only under `lastN` does the next page depend on what this one served.
    #[test]
    fn aggregates_are_counted_only_for_the_pages_of_a_last_n() {
        for (query, methods) in [
            ("format=aggregatedValues&aggrMethods=max&lastN=5", vec![AggrMethod::Max, AggrMethod::TotalCount]),
            ("format=aggregatedValues&aggrMethods=totalCount&lastN=5", vec![AggrMethod::TotalCount]),
            ("format=aggregatedValues&aggrMethods=max", vec![AggrMethod::Max]),
            ("format=temporalValues&aggrMethods=max&lastN=5", vec![AggrMethod::Max]),
        ] {
            let mut params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
            params.count_for_pages();
            assert_eq!(params.aggr_methods, Some(methods), "{query}");
        }
    }

    #[test]
    fn a_followed_page_asks_for_the_attributes_that_are_owed_alone() {
        let mut params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=speed,fuel&lastN=15").expect("a valid temporal query");
        params.narrow_to_owed(&"15 fuel".parse().expect("a list of owed instances"));
        assert_eq!(params.attrs, Some(vec!["fuel".parse().expect("a valid name")]));
    }
}
