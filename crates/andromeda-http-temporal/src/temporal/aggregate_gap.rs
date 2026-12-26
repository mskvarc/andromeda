//! What a source's own aggregates leave open about its part of a history
//! (clauses 5.7.3.4 and 5.7.4.4).
//!
//! A source may support no aggregated representation at all and refuse it
//! (clause 6.3.7), with its instances there to be asked for. One that does
//! judges the aggregates it is asked for on its own part. It refuses
//! a method over an Attribute it never recorded or recorded in units it cannot
//! combine, or answers a query without the entity it cannot aggregate. That says nothing about the merged entity, whose refusal is this
//! broker's to raise, and nothing about an Attribute the client leaves out.
//! `pick` and `omit` are applied here, once the parts are merged, so a source
//! judges the Attributes they leave out too.

use andromeda_federation::split_entities::SplitEntities;
use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;

/// What a source asked for its aggregates may fail to say of its part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AggregateGap {
    /// Nothing: no aggregate is asked for.
    Closed,
    /// The source is asked for every Attribute the client asks for and for no
    /// other. It refuses them all when it cannot aggregate one of them, which
    /// says so, or answers a query without the entity, which nothing in its
    /// answer tells from an entity it does not hold.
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
            (false, true, SplitEntities::Complete) | (false, false, SplitEntities::Split | SplitEntities::Complete) => AggregateGap::Refusal,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::aggregate_gap::AggregateGap;
    use andromeda_federation::split_entities::SplitEntities;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use pct::form;

    #[test]
    fn the_gap_follows_what_the_sources_are_told_of_the_attributes() {
        for (query, complete, split) in [
            ("format=aggregatedValues", AggregateGap::Refusal, AggregateGap::Refusal),
            ("format=aggregatedValues&attrs=speed", AggregateGap::Refusal, AggregateGap::Omission),
            ("format=aggregatedValues&pick=id,speed", AggregateGap::Omission, AggregateGap::Omission),
            ("options=aggregatedValues&omit=speed", AggregateGap::Omission, AggregateGap::Omission),
            ("pick=id,speed", AggregateGap::Closed, AggregateGap::Closed),
            ("format=temporalValues&attrs=speed", AggregateGap::Closed, AggregateGap::Closed),
        ] {
            let params: TemporalQueryParameters = form::from_str(query).expect("a valid temporal query");
            pretty_assertions::assert_eq!(AggregateGap::of(&params, SplitEntities::Complete), complete, "{query}");
            pretty_assertions::assert_eq!(AggregateGap::of(&params, SplitEntities::Split), split, "{query}");
        }
    }
}
