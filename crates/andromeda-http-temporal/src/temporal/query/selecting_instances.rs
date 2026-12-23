//! The instances the sources of a split query are asked for beside the datasets
//! it names, for the `attrs` list to select the entities by (clause 5.7.4.4).
//!
//! The request for them is made whatever the sources answered of the named
//! datasets. A source may leave out an entity it holds in other datasets alone,
//! and a registration that lists other datasets is not asked for the named ones,
//! so no answer says that every entity is known.
//!
//! What is asked for only to select is no part of the answer: it is kept beside
//! the answers, or narrowed out of them, before `lastN`, the page, the count and
//! the periods of the aggregates are decided.

use crate::temporal::{
    ProblemResponse,
    ResultInstanceExt,
    TemporalQueryParameters,
    query::{
        forwarding::{ForwardedHistory, TemporalForwarding},
        in_effect_gathering::GatheringRequest,
        split_contribution::ContributionShape,
        undecided_parts::latest_listed,
    },
};
use andromeda_federation::{outcome::ForwardedTemporalEntities, source_reach::SourceReach};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use andromeda_temporal::service::TemporalService;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// Ask for the latest instance of every attribute the `attrs` list of `request`
/// names, in every dataset, for the list to select the entities of `history`
/// by, which its sources answered as `shape` says.
///
/// # Errors
///
/// The failures of [`latest_listed`].
pub(super) async fn join_selecting_instances(
    service: &TemporalService,
    sources: TemporalForwarding<'_>,
    request: GatheringRequest<'_>,
    shape: ContributionShape,
    history: &mut ForwardedHistory,
) -> Result<(), ProblemResponse> {
    let answers = latest_listed(service, sources, request, SourceReach::Excluding(&history.failing), None).await?;
    let stop = match shape {
        ContributionShape::AsAnswered => PageStop::of(&history.sources, request.query.params),
        ContributionShape::GatheredWhole(_) | ContributionShape::HubAggregated(_) => None,
    };
    select_by(history, answers, stop);
    Ok(())
}

/// The end of the page several answers make together, the nearest instant one
/// of them stopped short at (clause 6.3.10).
#[derive(Debug, Clone, Copy)]
struct PageStop {
    /// The instant.
    at: DateTime<Utc>,
    /// The direction the page is read in.
    direction: PageDirection,
    /// The Temporal Property the instants are of.
    timeproperty: TimeProp,
}

impl PageStop {
    /// Where the page of `params` ends that `answers` make; `None` where each
    /// answered the whole window or named no end.
    fn of(answers: &[ForwardedTemporalEntities], params: &TemporalQueryParameters) -> Option<PageStop> {
        let direction = params.last_n.map_or(PageDirection::Forward, |requested| PageDirection::Backward { requested });
        let ends = answers.iter().filter_map(|answer| answer.nearest_range_end(direction));
        let at = ends.reduce(|left, right| direction.nearer(left, right))?;
        Some(PageStop {
            at,
            direction,
            timeproperty: params.timeproperty_or_default(),
        })
    }

    /// What `latest` holds past the end of the page; `None` when it holds
    /// nothing there.
    fn past(self, latest: &TemporalHistory) -> Option<TemporalHistory> {
        // clone: the instances also select their entity, whatever they lie past
        let mut document = latest.instances()?.clone();
        document.narrow_instances(|_, instance| {
            instance
                .instant_on(self.timeproperty)
                .is_some_and(|instant| !self.direction.holds(self.at, instant))
        });
        (document.instance_count() > 0).then_some(TemporalHistory::Instances(document))
    }
}

/// Take out of the aggregates `history` holds the latest instances of the
/// entities that hold none of a dataset `request` names, and select by them
/// beside the answers: an entity without one stays, and nothing of it is
/// aggregated.
///
/// # Errors
///
/// The classified failure of resolving the request context.
pub(super) async fn set_selecting_instances_apart(
    service: &TemporalService,
    request: GatheringRequest<'_>,
    history: &mut ForwardedHistory,
) -> Result<(), ProblemResponse> {
    let query = request.query;
    for source in &mut history.sources {
        let selecting = service
            .take_selecting_instances(&mut source.entities, query.params, query.context)
            .await
            .with_instance(query.instance)?;
        history.past_the_cut.extend(selecting);
    }
    Ok(())
}

/// Put `answers`, the latest listed instances, where `history` selects its
/// entities by them.
///
/// An entity its registration also answered the query with is only selected by
/// them: that answer already holds the instances of the named datasets, and one
/// without an `instanceId`, which clause 5.2.5 leaves optional, could not be
/// told from its copy. An entity its registration left out of that answer holds
/// none of them, and joins it. So does an instance past the `stop` of the page:
/// no part of the page is its copy, and it has the page name the attribute whose
/// values the next one holds.
fn select_by(history: &mut ForwardedHistory, answers: Vec<ForwardedTemporalEntities>, stop: Option<PageStop>) {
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
        let selecting: Vec<TemporalHistory> = answer
            .entities
            .extract_if(.., |entity| {
                entity.id().is_some_and(|entity_id| held.is_some_and(|held| held.contains(entity_id)))
            })
            .collect();
        answer
            .entities
            .extend(stop.into_iter().flat_map(|stop| selecting.iter().filter_map(move |latest| stop.past(latest))));
        history.past_the_cut.extend(selecting);
        history.sources.push(answer);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            TemporalQueryParameters,
            query::{
                forwarding::ForwardedHistory,
                selecting_instances::{PageStop, select_by},
            },
        },
        test_history::held_history,
    };
    use andromeda_federation::{
        outcome::ForwardedTemporalEntities,
        partial_page::PartialPage,
        result_budget::{ResultBudget, ResultLimits},
    };
    use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::{collections::HashSet, num::NonZeroU32};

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
        select_by(&mut history, vec![answer("a", &[1, 2]).await], None);
        assert_eq!(ids(&history.past_the_cut), ["urn:ngsi-ld:Vehicle:1"]);
        assert_eq!(
            ids(history.sources.iter().flat_map(|source| &source.entities)),
            ["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2", "urn:ngsi-ld:Vehicle:2"]
        );
    }

    /// Clause 6.3.10 leaves an instance past the end of a page to the next one,
    /// and the page names its attribute. One the page may hold only selects.
    #[tokio::test]
    async fn an_instance_past_the_end_of_the_page_joins_the_answer() {
        for (end, params, joins) in [
            ("2023-12-31T00:00:00Z", "", true),
            ("2024-01-01T00:00:00Z", "", false),
            ("2024-01-02T00:00:00Z", "lastN=2", true),
            ("2023-12-31T00:00:00Z", "lastN=2", false),
        ] {
            let params: TemporalQueryParameters = serde_urlencoded::from_str(params).expect("a valid temporal query");
            let range = format!("DateTime 2023-01-01T00:00:00Z-{end}/*").parse().expect("a content range");
            let cut = ForwardedTemporalEntities {
                partial_pages: vec![PartialPage::Ranged(range), PartialPage::Unranged],
                ..answer("a", &[1]).await
            };
            let stop = PageStop::of(&[cut], &params).expect("an answer cut short");
            assert_eq!(stop.past(&answer("a", &[1]).await.entities[0]).is_some(), joins, "{end} {params:?}");
        }
    }
}
