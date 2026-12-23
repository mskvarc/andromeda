//! The temporal parameters a forwarded temporal query carries (clauses 5.7.3.4,
//! 5.7.4.4, 6.3.12).

use crate::{forwarded_parameter::ForwardedParameter, forwarded_query::ForwardedQuery, source_paging::TemporalAnswer};
use andromeda_ngsi_ld_lexicon::{temporal_format::TemporalFormat, time::rendering::instant_text};
use andromeda_ngsi_ld_model::temporal::temporal_body::EvolutionShape;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

impl ForwardedQuery {
    /// The temporal window, representation and aggregation parameters a temporal
    /// query forwards (clauses 5.7.3.4, 5.7.4.4, 6.3.12), and the request for
    /// system-generated attributes every forwarded read carries.
    ///
    /// A source asked for [`TemporalAnswer::Instances`] is sent the window
    /// alone: no `format`, no aggregation and no `lastN`, so it answers with
    /// every normalized instance of the window. One asked for
    /// [`TemporalAnswer::Scope`] is sent the `lastN` that bounds the instances
    /// beside it.
    pub(super) fn push_temporal_parameters(&mut self, params: &TemporalQueryParameters, answer: TemporalAnswer) {
        self.push_optional(ForwardedParameter::Timerel, params.timerel.map(|timerel| timerel.to_string()));
        self.push_optional(ForwardedParameter::TimeAt, params.time_at.map(instant_text));
        self.push_optional(ForwardedParameter::EndTimeAt, params.end_time_at.map(instant_text));
        self.push_optional(ForwardedParameter::Timeproperty, params.timeproperty.map(|property| property.to_string()));
        match answer {
            TemporalAnswer::AsRequested => self.push_requested_representation(params),
            TemporalAnswer::Scope => self.push_last_n(params),
            TemporalAnswer::Instances => {}
        }
        self.push_system_attributes();
    }

    /// The representation and aggregation the client asked for.
    ///
    /// An aggregated representation (clause 4.5.19) is asked of the source as
    /// it was asked of this broker: an aggregate of a part is merged as the
    /// aggregate it is. Every other representation is asked as the normalized
    /// instances of the window (clause 4.5.7), whatever `format` or `options`
    /// token the client used: the answers of every holder are gathered as
    /// instances and written once, in the representation the client asked for,
    /// so `temporalValues` pairs are never merged as arrays.
    fn push_requested_representation(&mut self, params: &TemporalQueryParameters) {
        self.push_last_n(params);
        match EvolutionShape::of(params.selected_format()) {
            // The grouped extension format is never forwarded: grouping is applied by this broker after the merge, so a source is asked for the plain aggregated representation and `aggrGroupBy` stays local.
            EvolutionShape::Aggregates => {
                self.push(ForwardedParameter::Format, TemporalFormat::AggregatedValues.to_string());
                self.push_optional(
                    ForwardedParameter::AggrMethods,
                    params
                        .aggr_methods
                        .as_deref()
                        .filter(|methods| !methods.is_empty())
                        .map(|methods| methods.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")),
                );
                self.push_optional(
                    ForwardedParameter::AggrPeriodDuration,
                    params.aggr_period_duration.map(|period| period.as_iso8601()),
                );
            }
            EvolutionShape::Instances => {}
        }
    }

    /// The most instances the source answers of each stream.
    fn push_last_n(&mut self, params: &TemporalQueryParameters) {
        self.push_optional(ForwardedParameter::LastN, params.last_n.map(|last_n| last_n.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        forwarded_query::{
            ForwardedQuery,
            client_query::{ClientQuery, TemporalTraversal},
        },
        source_paging::TemporalAnswer,
    };
    use andromeda_ngsi_ld_model::temporal::temporal_body::EvolutionShape;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

    fn forwarded(query: &str, answer: TemporalAnswer) -> String {
        let params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
        let mut forwarded = ForwardedQuery::default();
        forwarded.push_temporal_parameters(&params, answer);
        forwarded.to_query_string()
    }

    /// Clause 5.7.4.4: an aggregate of an entity held in several parts is one
    /// of its merged instances, so a source is asked for the instances of the
    /// window rather than for an aggregate, a format or a `lastN` of its own.
    #[test]
    fn the_instance_representation_drops_every_aggregation_parameter() {
        let query = "timerel=after&timeAt=2020-01-01T00:00:00Z&format=aggregatedValues&aggrMethods=avg,max&aggrPeriodDuration=PT1H&lastN=5";
        pretty_assertions::assert_eq!(
            forwarded(query, TemporalAnswer::Instances),
            "timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&options=sysAttrs"
        );
        let requested = forwarded(query, TemporalAnswer::AsRequested);
        assert!(
            requested.contains("aggrMethods=avg%2Cmax") && requested.contains("format=aggregatedValues"),
            "{requested}"
        );
    }

    /// What a source is asked for is the shape its answer is read in: the
    /// request for the instances of an aggregated query, and the one for its
    /// latest ones, which drops the `format`, are answered with instances.
    #[test]
    fn an_answer_is_read_in_the_shape_its_request_asks_for() {
        let id = "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier");
        for query in [
            "",
            "format=temporalValues",
            "format=aggregatedValues&aggrMethods=avg",
            "options=aggregatedValues&aggrMethods=avg",
        ] {
            let client: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
            for params in [client.clone(), client.latest_in_window()] {
                for answer in [TemporalAnswer::AsRequested, TemporalAnswer::Instances, TemporalAnswer::Scope] {
                    let mut forwarded = ForwardedQuery::default();
                    forwarded.push_temporal_parameters(&params, answer);
                    let asked = if forwarded.to_query_string().contains("format=aggregatedValues") {
                        EvolutionShape::Aggregates
                    } else {
                        EvolutionShape::Instances
                    };
                    let retrieval = ClientQuery::TemporalRetrieve {
                        id: &id,
                        params: &params,
                        traversal: TemporalTraversal::WalkedHere,
                    };
                    for client in [ClientQuery::TemporalQuery(&params), retrieval] {
                        pretty_assertions::assert_eq!(answer.shape(client), asked, "{query} {answer:?}");
                    }
                }
            }
        }
    }

    /// A `temporalValues` read is asked of a source as the normalized instances
    /// of the window, so the answers of every holder merge as instances.
    #[test]
    fn a_temporal_values_read_is_asked_as_instances() {
        let requested = forwarded(
            "timerel=after&timeAt=2020-01-01T00:00:00Z&format=temporalValues&lastN=3",
            TemporalAnswer::AsRequested,
        );
        pretty_assertions::assert_eq!(requested, "timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&lastN=3&options=sysAttrs");
    }

    /// Clause 4.8: an instance carries its system times only when asked, and
    /// clause 4.5.5.3 reads `modifiedAt` to settle a conflict, so every window
    /// asks for them, on a system time or not, whether the client did or not.
    #[test]
    fn every_forwarded_temporal_read_asks_for_system_attributes() {
        for answer in [TemporalAnswer::Instances, TemporalAnswer::AsRequested, TemporalAnswer::Scope] {
            pretty_assertions::assert_eq!(
                forwarded("timerel=after&timeAt=2020-01-01T00:00:00Z&timeproperty=modifiedAt", answer),
                "timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&timeproperty=modifiedAt&options=sysAttrs"
            );
            pretty_assertions::assert_eq!(
                forwarded("timerel=after&timeAt=2020-01-01T00:00:00Z", answer),
                "timerel=after&timeAt=2020-01-01T00%3A00%3A00Z&options=sysAttrs"
            );
        }
    }
}
