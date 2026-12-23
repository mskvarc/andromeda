//! Who keeps the instances of the datasets a temporal query names (clause
//! 5.7.4.4).
//!
//! Step S8 keeps them once the entities are selected, and the filters and the
//! `attrs` list select over the instances of every dataset. A source of a split
//! query is told neither, so it cannot tell which instances of another dataset
//! select an entity, and answers all of them. That moves what the response
//! leaves out, which is a page of each stream at most while a source answers a
//! page. A source asked for its whole history, or for its last instances, would
//! move or count far more: it keeps the named datasets itself then, and is
//! asked for the latest instance of each listed attribute in every dataset
//! beside them, which is all the list needs to select.

use crate::temporal::{
    ProblemResponse,
    TemporalQueryParameters,
    query::{
        forwarding::{ForwardedHistory, HistoryReach, TemporalForwarding},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        undecided_parts::latest_listed,
    },
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, source_reach::SourceReach, split_entities::SplitEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::service::TemporalService;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

/// Who keeps the instances of the named datasets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DatasetKeeping {
    /// Each source, of its own part: nothing here reads the others.
    Sources,
    /// This broker, once a filter or the `attrs` list was applied to the
    /// instances of every dataset.
    Merge,
    /// Each source, and the `attrs` list selects by the latest instances they
    /// are asked for apart.
    SourcesBesideSelection,
}

impl DatasetKeeping {
    /// Who keeps them for `params`, whose sources are asked under `split` and
    /// answer as `shape` says.
    pub(super) fn of(params: &TemporalQueryParameters, split: SplitEntities, shape: ContributionShape) -> DatasetKeeping {
        let bounded = params.last_n.is_none() && shape.reach() == HistoryReach::AsAnswered;
        match split {
            SplitEntities::Split if params.names_datasets() && params.filters_merged_entities() => DatasetKeeping::Merge,
            SplitEntities::Split if params.names_datasets() && params.selects_over_every_dataset() && bounded => DatasetKeeping::Merge,
            SplitEntities::Split if params.names_datasets() && params.selects_over_every_dataset() => DatasetKeeping::SourcesBesideSelection,
            SplitEntities::Split | SplitEntities::Complete => DatasetKeeping::Sources,
        }
    }

    /// `params` as the sources are asked for them. Without the list, which a
    /// split query is forwarded without all the same, nothing withholds the
    /// `datasetId`s.
    pub(super) fn asked(self, params: Cow<'_, TemporalQueryParameters>) -> Cow<'_, TemporalQueryParameters> {
        match self {
            DatasetKeeping::Sources | DatasetKeeping::Merge => params,
            DatasetKeeping::SourcesBesideSelection => Cow::Owned(params.without_attribute_list()),
        }
    }
}

/// Ask for the latest instance of every attribute the `attrs` list of `request`
/// names, in every dataset, for the list to select the entities of `history`
/// by.
///
/// # Errors
///
/// The failures of [`latest_listed`].
pub(super) async fn join_selecting_instances(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    history: &mut ForwardedHistory,
) -> Result<(), ProblemResponse> {
    let answers = latest_listed(service, sources, request, SourceReach::Excluding(&history.failing), None).await?;
    select_by(history, answers);
    Ok(())
}

/// Put `answers`, the latest listed instances, where `history` selects its
/// entities by them.
///
/// An entity its registration also answered the query with is only selected by
/// them: that answer already holds the instances of the named datasets, and one
/// without an `instanceId`, which clause 5.2.5 leaves optional, could not be
/// told from its copy. An entity its registration left out of that answer holds
/// none of them, and joins it.
fn select_by(history: &mut ForwardedHistory, answers: Vec<ForwardedTemporalEntities>) {
    let mut answered: HashMap<Identifier, HashSet<Identifier>> = HashMap::new();
    for source in &history.sources {
        // clone: the sets outlive the answers, which the entities left out join
        if let Some(registration) = source.registration_id.clone() {
            answered
                .entry(registration)
                .or_default()
                .extend(source.entities.iter().filter_map(TemporalHistory::id).cloned());
        }
    }
    let answered = answered;
    for mut answer in answers {
        let held = answer.registration_id.as_ref().and_then(|registration| answered.get(registration));
        history.past_the_cut.extend(answer.entities.extract_if(.., |entity| {
            entity.id().is_some_and(|entity_id| held.is_some_and(|held| held.contains(entity_id)))
        }));
        history.sources.push(answer);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            TemporalQueryParameters,
            query::{
                dataset_keeping::{DatasetKeeping, select_by},
                forwarding::ForwardedHistory,
                split_contribution::ContributionShape,
            },
        },
        test_history::held_history,
    };
    use andromeda_federation::{
        aggregation_gathering::AggregationGathering,
        outcome::ForwardedTemporalEntities,
        result_budget::{ResultBudget, ResultLimits},
        split_entities::SplitEntities,
    };
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::{borrow::Cow, collections::HashSet, num::NonZeroU32};

    /// Clause 5.7.4.4 keeps the named datasets after the filters and the list
    /// were applied. A source bounded to a page answers every dataset of a list,
    /// and one that would answer its history or count its last instances does
    /// not.
    #[test]
    fn the_sources_keep_the_datasets_where_answering_every_one_would_not_be_bounded() {
        let (page, overlaps, every) = (
            AggregationGathering::OverlapsAgain,
            AggregationGathering::OverlapsAgain,
            AggregationGathering::EveryInstance,
        );
        for (raw, gathering, split) in [
            ("datasetId=@none", page, DatasetKeeping::Sources),
            ("datasetId=@none&lastN=2", page, DatasetKeeping::Sources),
            ("attrs=speed&lastN=2", page, DatasetKeeping::Sources),
            ("attrs=speed&datasetId=@none", page, DatasetKeeping::Merge),
            ("attrs=speed&datasetId=@none&lastN=2", page, DatasetKeeping::SourcesBesideSelection),
            ("attrs=speed&datasetId=@none&q=speed%3E1", page, DatasetKeeping::Merge),
            ("datasetId=@none&q=speed%3E1&lastN=2", page, DatasetKeeping::Merge),
            ("format=aggregatedValues&attrs=speed&datasetId=@none", overlaps, DatasetKeeping::Merge),
            (
                "format=aggregatedValues&attrs=speed&datasetId=@none",
                every,
                DatasetKeeping::SourcesBesideSelection,
            ),
            ("format=aggregatedValues&datasetId=@none", every, DatasetKeeping::Sources),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(raw).expect("a valid temporal query");
            let keeping = |split| DatasetKeeping::of(&params, split, ContributionShape::of(split, &params, gathering));
            assert_eq!(keeping(SplitEntities::Split), split, "{raw} under {gathering:?}");
            assert_eq!(keeping(SplitEntities::Complete), DatasetKeeping::Sources, "{raw} under {gathering:?}");
        }
    }

    #[test]
    fn a_source_that_keeps_the_datasets_is_asked_without_the_list() {
        let params: TemporalQueryParameters = serde_urlencoded::from_str("attrs=speed&datasetId=@none&lastN=2").expect("a valid temporal query");
        for (keeping, told) in [
            (DatasetKeeping::Sources, true),
            (DatasetKeeping::Merge, true),
            (DatasetKeeping::SourcesBesideSelection, false),
        ] {
            let asked = keeping.asked(Cow::Borrowed(&params));
            assert_eq!(asked.attrs.is_some(), told, "{keeping:?}");
            assert_eq!((&asked.dataset_id, asked.last_n), (&params.dataset_id, params.last_n), "{keeping:?}");
        }
    }

    /// What the registration `name` answers of the vehicles `numbers`.
    async fn answer(name: &str, numbers: &[u32]) -> ForwardedTemporalEntities {
        let mut entities = Vec::new();
        for number in numbers {
            let vehicle = json!({
                "id": format!("urn:ngsi-ld:Vehicle:{number}"),
                "type": "Vehicle",
                "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}],
            });
            entities.push(held_history(vehicle).await);
        }
        ForwardedTemporalEntities {
            registration_id: Some(format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")),
            mode: ForwardingMode::Inclusive,
            entities,
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// The identifiers of `entities`.
    fn ids<'h>(entities: impl IntoIterator<Item = &'h TemporalHistory>) -> Vec<String> {
        entities.into_iter().filter_map(TemporalHistory::id).map(ToString::to_string).collect()
    }

    /// An instance without an `instanceId` can't be told from its copy, so one
    /// its registration answered already joins no answer a second time.
    #[tokio::test]
    async fn an_instance_only_selects_the_entity_its_registration_answered() {
        let mut history = ForwardedHistory {
            sources: vec![answer("a", &[1]).await, answer("b", &[2]).await],
            budget: ResultBudget::new(ResultLimits {
                distinct_entities: NonZeroU32::MIN,
                source_rows: NonZeroU32::MIN,
            }),
            refusing: Vec::new(),
            failing: Vec::new(),
            unjudged: Vec::new(),
            undecided: HashSet::new(),
            past_the_cut: Vec::new(),
        };
        select_by(&mut history, vec![answer("a", &[1, 2]).await]);
        assert_eq!(ids(&history.past_the_cut), ["urn:ngsi-ld:Vehicle:1"]);
        assert_eq!(
            ids(history.sources.iter().flat_map(|source| &source.entities)),
            ["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:2"]
        );
    }
}
