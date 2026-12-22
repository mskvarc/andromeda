//! The count of instances a source is asked for beside the client's own
//! aggregation methods (clauses 5.7.3.4 and 5.7.4.4).
//!
//! A source that is not told which Attributes the client requests judges none
//! of them, and leaves out every period a method obtains no value for. Its
//! `totalCount` says which periods held instances, so this broker can tell
//! that a value is missing and judge the instances behind it. The count is
//! this broker's own question: it leaves the answer once it is read.

use crate::temporal::{TemporalQueryParameters, aggregate_gap::AggregateGap};
use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::aggregation_eligibility::counting_only;
use std::borrow::Cow;

/// Whether the sources are asked for `totalCount` on this broker's account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstanceCount {
    /// They are asked for the client's methods alone: the client asks for the
    /// count itself, or no source leaves a requested Attribute unjudged.
    NotAdded,
    /// They are asked for the count beside the client's methods.
    Added,
}

impl InstanceCount {
    /// Whether the count joins the methods of `params`, whose sources are
    /// asked under `split`.
    pub(crate) fn of(params: &TemporalQueryParameters, split: SplitEntities) -> InstanceCount {
        let requested = params.pick.is_some() || params.attrs.is_some();
        let methods = params.aggr_methods.as_deref().unwrap_or_default();
        let judged_here = methods.iter().any(|method| !counting_only(*method)) && !methods.contains(&AggrMethod::TotalCount);
        match AggregateGap::of(params, split) {
            AggregateGap::Omission if requested && judged_here => InstanceCount::Added,
            AggregateGap::Omission | AggregateGap::Refusal | AggregateGap::Closed => InstanceCount::NotAdded,
        }
    }

    /// What the sources are asked in place of `params`.
    pub(crate) fn asked(self, params: &TemporalQueryParameters) -> Cow<'_, TemporalQueryParameters> {
        match self {
            InstanceCount::NotAdded => Cow::Borrowed(params),
            InstanceCount::Added => Cow::Owned(params.counting_instances()),
        }
    }

    /// Leave in the answers of `sources` only the methods the client asked
    /// for.
    pub(crate) fn leave_out_of(self, sources: &mut [ForwardedTemporalEntities]) {
        match self {
            InstanceCount::NotAdded => {}
            InstanceCount::Added => {
                for entity in sources.iter_mut().flat_map(|source| source.entities.iter_mut()) {
                    match entity {
                        TemporalHistory::Aggregates(aggregates) => aggregates.remove_method(AggrMethod::TotalCount),
                        TemporalHistory::Instances(_) => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{TemporalQueryParameters, instance_count::InstanceCount},
        test_history::held_aggregates,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, split_entities::SplitEntities};
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use sonic_rs::json;

    fn query(raw: &str) -> TemporalQueryParameters {
        serde_urlencoded::from_str(raw).expect("a valid temporal query")
    }

    /// A source is told `attrs` unless the query is split, and `pick` never,
    /// and only a method some data type is N/A for needs the count.
    #[test]
    fn the_count_is_added_where_a_source_is_not_told_a_requested_attribute() {
        for (raw, complete, split) in [
            ("aggrMethods=avg&attrs=speed", InstanceCount::NotAdded, InstanceCount::Added),
            ("aggrMethods=avg&pick=id,speed", InstanceCount::Added, InstanceCount::Added),
            ("aggrMethods=avg,distinctCount&pick=id,speed", InstanceCount::Added, InstanceCount::Added),
            ("aggrMethods=avg,totalCount&pick=id,speed", InstanceCount::NotAdded, InstanceCount::NotAdded),
            ("aggrMethods=distinctCount&pick=id,speed", InstanceCount::NotAdded, InstanceCount::NotAdded),
            ("aggrMethods=avg&omit=speed", InstanceCount::NotAdded, InstanceCount::NotAdded),
            ("aggrMethods=avg", InstanceCount::NotAdded, InstanceCount::NotAdded),
        ] {
            let params = query(&format!("format=aggregatedValues&{raw}"));
            pretty_assertions::assert_eq!(InstanceCount::of(&params, SplitEntities::Complete), complete, "{raw}");
            pretty_assertions::assert_eq!(InstanceCount::of(&params, SplitEntities::Split), split, "{raw}");
        }
        pretty_assertions::assert_eq!(InstanceCount::of(&query("pick=id,speed"), SplitEntities::Complete), InstanceCount::NotAdded);
    }

    #[test]
    fn an_added_count_is_asked_for_and_leaves_the_answer() {
        let params = query("format=aggregatedValues&aggrMethods=avg&pick=id,speed");
        let answered = || {
            vec![ForwardedTemporalEntities {
                registration_id: None,
                mode: ForwardingMode::Inclusive,
                entities: vec![held_aggregates(&json!({
                    "id": "urn:ngsi-ld:Vehicle:1",
                    "type": "Vehicle",
                    "speed": {
                        "type": "Property",
                        "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]],
                        "totalCount": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]],
                    },
                }))],
                warnings: Vec::new(),
                linked_map: None,
                partial_pages: Vec::new(),
            }]
        };
        for (count, asked, left) in [
            (InstanceCount::Added, vec![AggrMethod::Avg, AggrMethod::TotalCount], vec![AggrMethod::Avg]),
            (InstanceCount::NotAdded, vec![AggrMethod::Avg], vec![AggrMethod::Avg, AggrMethod::TotalCount]),
        ] {
            pretty_assertions::assert_eq!(count.asked(&params).aggr_methods.as_deref(), Some(asked.as_slice()));
            let mut sources = answered();
            count.leave_out_of(&mut sources);
            let TemporalHistory::Aggregates(entity) = &sources[0].entities[0] else {
                panic!("the source answered its aggregates");
            };
            let methods: Vec<AggrMethod> = entity.attrs["speed"][0].aggregates.iter().map(|aggregate| aggregate.method).collect();
            pretty_assertions::assert_eq!(methods, left, "{count:?}");
        }
    }
}
