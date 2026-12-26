//! The aggregation methods a source is asked for beside the client's own, to
//! judge its aggregates by (clauses 5.7.3.4 and 5.7.4.4).
//!
//! A source that is not told which Attributes the client requests judges none
//! of them, and leaves out every period a method obtains no value for. Its
//! `totalCount` says which periods held instances, so this broker can tell
//! that a value is missing and judge the instances behind it. The deviation of
//! a single number is missing too, and `sumsq` is defined for exactly the data
//! types `stddev` is and has a value there (Tables 4.5.19.1-1 and 4.5.19.1-2),
//! so it says whether a missing deviation is one of those. The methods are
//! this broker's own question: they leave the answer once it is read.

use crate::temporal::{TemporalQueryParameters, aggregate_gap::AggregateGap};
use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::aggregation_eligibility::counting_only;
use std::borrow::Cow;

/// The methods the sources are asked for on this broker's account, none of
/// which the client asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JudgingMethods(Vec<AggrMethod>);

impl JudgingMethods {
    /// The methods that join those of `params`, whose sources are asked under
    /// `split`: none unless a source may leave a requested Attribute unjudged
    /// and a method some data type is N/A for is asked for.
    pub(crate) fn of(params: &TemporalQueryParameters, split: SplitEntities) -> JudgingMethods {
        let requested = params.pick.is_some() || params.attrs.is_some();
        let methods = params.aggr_methods.as_deref().unwrap_or_default();
        let judged_here = requested && AggregateGap::of(params, split) == AggregateGap::Omission && methods.iter().any(|method| !counting_only(*method));
        if !judged_here {
            return JudgingMethods(Vec::new());
        }
        let deviating = methods.contains(&AggrMethod::StdDev);
        JudgingMethods(
            [AggrMethod::TotalCount]
                .into_iter()
                .chain(deviating.then_some(AggrMethod::SumSq))
                .filter(|method| !methods.contains(method))
                .collect(),
        )
    }

    /// What the sources are asked in place of `params`.
    pub(crate) fn asked<'p>(&self, params: &'p TemporalQueryParameters) -> Cow<'p, TemporalQueryParameters> {
        if self.0.is_empty() {
            Cow::Borrowed(params)
        } else {
            Cow::Owned(params.asking_also(&self.0))
        }
    }

    /// Leave in the answers of `sources` only the methods the client asked
    /// for.
    pub(crate) fn leave_out_of(&self, sources: &mut [ForwardedTemporalEntities]) {
        if self.0.is_empty() {
            return;
        }
        for entity in sources.iter_mut().flat_map(|source| source.entities.iter_mut()) {
            match entity {
                TemporalHistory::Aggregates(aggregates) => self.0.iter().for_each(|method| aggregates.remove_method(*method)),
                TemporalHistory::Instances(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{TemporalQueryParameters, judging_methods::JudgingMethods},
        test_history::held_aggregates,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use pct::form;
    use sonic_rs::json;

    fn query(raw: &str) -> TemporalQueryParameters {
        form::from_str(raw).expect("a valid temporal query")
    }

    /// A source is told `attrs` unless the query is split, and `pick` never,
    /// and only a method some data type is N/A for needs judging.
    #[test]
    fn a_method_is_added_where_a_source_is_not_told_a_requested_attribute() {
        let none = JudgingMethods(Vec::new());
        let counted = JudgingMethods(vec![AggrMethod::TotalCount]);
        for (raw, complete, split) in [
            ("aggrMethods=avg&attrs=speed", &none, &counted),
            ("aggrMethods=avg&pick=id,speed", &counted, &counted),
            ("aggrMethods=avg,distinctCount&pick=id,speed", &counted, &counted),
            ("aggrMethods=avg,totalCount&pick=id,speed", &none, &none),
            ("aggrMethods=distinctCount&pick=id,speed", &none, &none),
            ("aggrMethods=avg&omit=speed", &none, &none),
            ("aggrMethods=avg", &none, &none),
        ] {
            let params = query(&format!("format=aggregatedValues&{raw}"));
            pretty_assertions::assert_eq!(&JudgingMethods::of(&params, SplitEntities::Complete), complete, "{raw}");
            pretty_assertions::assert_eq!(&JudgingMethods::of(&params, SplitEntities::Split), split, "{raw}");
        }
        pretty_assertions::assert_eq!(JudgingMethods::of(&query("pick=id,speed"), SplitEntities::Complete), none);
    }

    /// Tables 4.5.19.1-1 and 4.5.19.1-2 define `sumsq` for the data types they
    /// define `stddev` for, and it has a value over a single number.
    #[test]
    fn the_sum_of_squares_is_added_beside_the_deviation() {
        for (methods, added) in [
            ("stddev", vec![AggrMethod::TotalCount, AggrMethod::SumSq]),
            ("stddev,totalCount", vec![AggrMethod::SumSq]),
            ("sumsq,stddev", vec![AggrMethod::TotalCount]),
            ("sumsq", vec![AggrMethod::TotalCount]),
        ] {
            let params = query(&format!("format=aggregatedValues&pick=id,speed&aggrMethods={methods}"));
            pretty_assertions::assert_eq!(JudgingMethods::of(&params, SplitEntities::Complete), JudgingMethods(added), "{methods}");
        }
    }

    #[test]
    fn an_added_method_is_asked_for_and_leaves_the_answer() {
        let params = query("format=aggregatedValues&aggrMethods=stddev&pick=id,speed");
        let answered = || {
            vec![ForwardedTemporalEntities {
                registration_id: None,
                mode: ForwardingMode::Inclusive,
                entities: vec![held_aggregates(&json!({
                    "id": "urn:ngsi-ld:Vehicle:1",
                    "type": "Vehicle",
                    "speed": {
                        "type": "Property",
                        "stddev": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]],
                        "totalCount": [[2, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]],
                        "sumsq": [[5, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]],
                    },
                }))],
                warnings: Vec::new(),
                linked_map: None,
                partial_pages: Vec::new(),
            }]
        };
        let every_asked = vec![AggrMethod::StdDev, AggrMethod::TotalCount, AggrMethod::SumSq];
        let every_answered = vec![AggrMethod::StdDev, AggrMethod::SumSq, AggrMethod::TotalCount];
        for (judging, asked, left) in [
            (JudgingMethods::of(&params, SplitEntities::Complete), every_asked, vec![AggrMethod::StdDev]),
            (JudgingMethods(Vec::new()), vec![AggrMethod::StdDev], every_answered),
        ] {
            pretty_assertions::assert_eq!(judging.asked(&params).aggr_methods.as_deref(), Some(asked.as_slice()));
            let mut sources = answered();
            judging.leave_out_of(&mut sources);
            let TemporalHistory::Aggregates(entity) = &sources[0].entities[0] else {
                panic!("the source answered its aggregates");
            };
            let methods: Vec<AggrMethod> = entity.attrs["speed"][0].aggregates.iter().map(|aggregate| aggregate.method).collect();
            pretty_assertions::assert_eq!(methods, left, "{judging:?}");
        }
    }
}
