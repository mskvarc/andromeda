//! The configured bounds a temporal operation is refused with
//! `TooManyResults` over (clause 5.5.6).

use andromeda_configuration::validate::config_key::{ConfigKey, ExtensionKey};
use derive_more::Display;
use strum::EnumIter;

/// What a `TooManyResults` refusal counted, and the setting that bounds it.
///
/// The rendering names the setting by its key path, so a client or an
/// operator reading the refusal knows which bound to narrow the request under
/// or to raise.
#[derive(Clone, Copy, Debug, Display, EnumIter, Eq, PartialEq)]
#[display("{_variant} ({})", self.setting())]
pub enum ResultBound {
    /// The history instances one delete-by-query would remove.
    #[display("history instances to delete")]
    DeleteByQueryMatches,
    /// The distinct groups one grouped aggregation would emit.
    #[display("aggregation groups")]
    AggregationGroups,
    /// The periods one page of an aggregated temporal read holds per attribute
    /// stream: a page of a grid the budget bounds, or a calendar grid whose
    /// page cannot end on a boundary that lays the grid within the budget.
    #[display("aggregation periods one page holds per attribute stream")]
    AggregationPeriods,
    /// The instances of one attribute sharing the instant at the edge of a
    /// temporal page, which the page carries whole.
    #[display("instances of one attribute sharing the instant at a page edge")]
    EdgeGroup,
}

impl ResultBound {
    /// The key that configures the bound.
    const fn setting(self) -> ConfigKey {
        match self {
            ResultBound::DeleteByQueryMatches => ConfigKey::Extension(ExtensionKey::TemporalDeleteByQueryMaxMatches),
            ResultBound::AggregationGroups => ConfigKey::Extension(ExtensionKey::TemporalAggregationGroupingMaxGroups),
            ResultBound::AggregationPeriods => ConfigKey::TemporalQueryMaxLastN,
            ResultBound::EdgeGroup => ConfigKey::TemporalQueryMaxEdgeGroup,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::result_bound::ResultBound;
    use andromeda_configuration::reference::descriptor::configuration_descriptor;
    use pretty_assertions::assert_eq;
    use sonic_rs::{JsonContainerTrait, JsonValueTrait};
    use std::collections::BTreeSet;
    use strum::IntoEnumIterator;

    #[test]
    fn each_bound_renders_what_it_counts_and_the_key_that_sets_it() {
        let rendered: Vec<String> = ResultBound::iter().map(|bound| bound.to_string()).collect();
        assert_eq!(
            rendered,
            [
                "history instances to delete (extensions.temporal_delete_by_query.max_matches)",
                "aggregation groups (extensions.temporal_aggregation_grouping.max_groups)",
                "aggregation periods one page holds per attribute stream (temporal.query.max_last_n)",
                "instances of one attribute sharing the instant at a page edge (temporal.query.max_edge_group)",
            ]
        );
    }

    /// An operator raises a bound by the key its refusal names, so that key
    /// is one the configuration file holds.
    #[test]
    fn every_bound_names_a_key_of_the_configuration_file() {
        let descriptor = sonic_rs::to_string(&configuration_descriptor().expect("the configuration is listed"))
            .and_then(|text| sonic_rs::from_str::<sonic_rs::Value>(&text))
            .expect("the descriptor serialises");
        let keys: BTreeSet<&str> = descriptor["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key["path"].as_str())
            .collect();
        let unknown: Vec<String> = ResultBound::iter()
            .map(|bound| bound.setting().to_string())
            .filter(|path| !keys.contains(path.as_str()))
            .collect();
        assert_eq!(unknown, [] as [String; 0]);
    }
}
