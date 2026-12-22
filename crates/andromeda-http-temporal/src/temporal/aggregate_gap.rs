//! What a source's own aggregates leave open about its part of a history
//! (clauses 5.7.3.4 and 5.7.4.4).
//!
//! A source judges the aggregates it is asked for on its own part. It refuses
//! a method over an Attribute it never recorded or recorded in units it cannot
//! combine, which says nothing about the merged entity, and nothing about an
//! Attribute the client leaves out. `pick` and `omit` are applied here, once
//! the parts are merged, so a source judges the Attributes they leave out too.

use andromeda_federation::split_entities::SplitEntities;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

/// What a source asked for its aggregates may fail to say of its part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AggregateGap {
    /// Nothing: the client leaves no Attribute out, so what a source refuses
    /// is what the client asked for.
    Closed,
    /// The source is told which Attributes the client names, and refuses them
    /// all when it cannot aggregate one of them.
    Refusal,
    /// The source is not told which Attributes the client leaves out. It
    /// refuses the request over one of them, or answers a query without the
    /// entities holding it.
    Omission,
}

impl AggregateGap {
    /// The gap of `params`, whose sources are asked under `split`.
    pub(crate) fn of(params: &TemporalQueryParameters, split: SplitEntities) -> AggregateGap {
        if !params.parse_format().is_ok_and(|format| format.is_aggregated()) {
            return AggregateGap::Closed;
        }
        let projected = params.pick.is_some() || params.omit.is_some();
        match (projected, params.attrs.is_some(), split) {
            // Clause 5.7.4.4: `attrs` is removed from a split query before it is forwarded.
            (true, true | false, SplitEntities::Split | SplitEntities::Complete) | (false, true, SplitEntities::Split) => AggregateGap::Omission,
            (false, true, SplitEntities::Complete) => AggregateGap::Refusal,
            (false, false, SplitEntities::Split | SplitEntities::Complete) => AggregateGap::Closed,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::aggregate_gap::AggregateGap;
    use andromeda_federation::split_entities::SplitEntities;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

    #[test]
    fn the_gap_follows_what_the_sources_are_told_of_the_attributes() {
        for (query, complete, split) in [
            ("format=aggregatedValues", AggregateGap::Closed, AggregateGap::Closed),
            ("format=aggregatedValues&attrs=speed", AggregateGap::Refusal, AggregateGap::Omission),
            ("format=aggregatedValues&pick=id,speed", AggregateGap::Omission, AggregateGap::Omission),
            ("options=aggregatedValues&omit=speed", AggregateGap::Omission, AggregateGap::Omission),
            ("pick=id,speed", AggregateGap::Closed, AggregateGap::Closed),
            ("format=temporalValues&attrs=speed", AggregateGap::Closed, AggregateGap::Closed),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(query).expect("a valid temporal query");
            pretty_assertions::assert_eq!(AggregateGap::of(&params, SplitEntities::Complete), complete, "{query}");
            pretty_assertions::assert_eq!(AggregateGap::of(&params, SplitEntities::Split), split, "{query}");
        }
    }
}
