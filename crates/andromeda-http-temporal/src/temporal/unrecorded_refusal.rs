//! Refusing an aggregated read over an Attribute that was recorded nowhere
//! (clauses 5.7.3.4 and 5.7.4.4).
//!
//! Such an Attribute has no data type, so no method that reads its values is
//! defined for it, whichever broker would have held it. This broker can say so of
//! its own history alone. A source that was told the names a read requests has
//! judged them: it answers, or refuses the request over one of them, which it
//! doesn't name and which another holder may have recorded. The instances gathered
//! after a refusal account for every Attribute they hold. The Attributes nothing
//! accounts for are asked about together, where that asks less than the sources
//! refused already, and each alone where they refuse those too. One that every
//! source asked about it alone refuses is refused here. A source is told no names
//! when `pick` is applied here, when a split query travels without its `attrs`, and
//! when it was asked for instances.
//!
//! A source that gave no answer, or aggregates nothing at all, says nothing of an
//! Attribute it may have recorded, so the read is not refused on its account.

use crate::{
    error::temporal_problem,
    temporal::{
        ProblemResponse,
        ResultInstanceExt,
        TemporalQueryParameters,
        aggregate_gap::AggregateGap,
        query::forwarding::{HistoryReach, forwarding_outcome},
        retrieve_aggregation::{RetrievalAggregation, RetrievalRound},
    },
};
use andromeda_federation::{
    aggregation_gathering::AggregationGathering,
    asked_source::{AskedSource, JointJudgement, judged_together},
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    query_forwarding_error::QueryForwardingError,
    refused_aggregate::RefusedAggregate,
    request::ForwardRetrieveRequest,
    source_reach::SourceReach,
    split_entities::SplitEntities,
};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_ngsi_ld_request::error::ParameterError;
use andromeda_temporal::{error::TemporalError, unrecorded_attributes::UnrecordedAttributes};
use axum::http::Uri;
use std::slice;

/// Whether the sources of a read know which Attributes it requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NamesTold {
    /// They were asked for the aggregates of every one of them.
    All,
    /// They were asked for more, or for instances.
    Not,
}

impl NamesTold {
    /// Whether the sources of the read of `params`, asked under `split` and
    /// `reach`, know them.
    pub(super) fn of(params: &TemporalQueryParameters, split: SplitEntities, reach: HistoryReach) -> NamesTold {
        match (reach, AggregateGap::of(params, split)) {
            (HistoryReach::AsAnswered, AggregateGap::Refusal) => NamesTold::All,
            (HistoryReach::AsAnswered, AggregateGap::Closed | AggregateGap::Omission)
            | (HistoryReach::Complete(_) | HistoryReach::Scope, AggregateGap::Closed | AggregateGap::Refusal | AggregateGap::Omission) => NamesTold::Not,
        }
    }

    /// What `asked`, the sources of the read, make of the Attributes, when they
    /// know them.
    pub(super) const fn asked(self, asked: &[AskedSource]) -> Option<&[AskedSource]> {
        match self {
            NamesTold::All => Some(asked),
            NamesTold::Not => None,
        }
    }
}

/// What asking the sources of a read about some Attributes gives.
pub(super) struct Judged {
    /// What each source makes of them.
    pub(super) asked: Vec<AskedSource>,
    /// The sources that gave no answer, each with its warnings and no entity.
    pub(super) failures: Vec<ForwardedTemporalEntities>,
}

/// The sources of a read, which can be asked about the Attributes it requests.
pub(super) trait AskableSources: Sync {
    /// Ask the sources whether they refuse to aggregate `attributes`.
    ///
    /// # Errors
    ///
    /// The classified failure of the forwarding.
    fn ask(&self, attributes: Vec<AttributeName>) -> impl Future<Output = Result<Judged, ProblemResponse>> + Send;
}

/// Refuse the read of `sources` over the first of `unrecorded` that was recorded
/// nowhere, or answer the sources that failed to say. `told` is what the sources
/// make of the read, when they know the names it requests.
///
/// # Errors
///
/// The clause 5.7.4.4 `InvalidRequest`, and the failures of
/// [`AskableSources::ask`].
pub(super) async fn refuse(
    unrecorded: UnrecordedAttributes,
    told: Option<&[AskedSource]>,
    sources: &impl AskableSources,
    instance: &Uri,
) -> Result<Vec<ForwardedTemporalEntities>, ProblemResponse> {
    let UnrecordedAttributes { attributes, requested, method } = unrecorded;
    let refusing = |attribute| temporal_problem(&TemporalError::from(ParameterError::AggregationIneligible { attribute, method }), instance);
    let mut failures = Vec::new();
    let mut open = match told {
        Some(asked) => undecided(attributes, asked, &requested).map_err(refusing)?,
        None => attributes,
    };
    if told.is_none() || (open.len() > 1 && open.len() < requested.len()) {
        let judged = sources.ask(open.clone()).await?; // clone: the request owns the names it is made of
        failures.extend(judged.failures);
        let named = open.clone(); // clone: the names asked about are read while they are judged
        open = undecided(open, &judged.asked, &named).map_err(refusing)?;
    }
    for attribute in open {
        let judged = sources.ask(vec![attribute.clone()]).await?; // clone: the request owns the name, which the refusal gives
        failures.extend(judged.failures);
        match judged_together(&judged.asked, slice::from_ref(&attribute), &attribute) {
            JointJudgement::Refused => return Err(refusing(attribute)),
            JointJudgement::Open | JointJudgement::Undecided => {}
        }
    }
    Ok(failures)
}

/// Those of `attributes` that `asked`, the sources asked about `named` together,
/// leave undecided.
///
/// # Errors
///
/// The first Attribute they refuse.
fn undecided(attributes: Vec<AttributeName>, asked: &[AskedSource], named: &[AttributeName]) -> Result<Vec<AttributeName>, AttributeName> {
    attributes
        .into_iter()
        .filter_map(|attribute| match judged_together(asked, named, &attribute) {
            JointJudgement::Open => None,
            JointJudgement::Undecided => Some(Ok(attribute)),
            JointJudgement::Refused => Some(Err(attribute)),
        })
        .collect()
}

/// What the sources of `first` and `then` make of the Attributes `then` was asked
/// about: those of `failing` gave the first request no answer and were not asked
/// again.
pub(super) fn asked_in_all(first: &[AskedSource], failing: &[Identifier], then: Vec<AskedSource>) -> Vec<AskedSource> {
    // clone: the read goes on with what the sources first answered
    first
        .iter()
        .filter(|source| failing.contains(&source.registration))
        .cloned()
        .chain(then)
        .collect()
}

/// The warnings `answers` hold of the registrations of `failing`, each beside no
/// entity: a refusal of what was asked is a step of the read, and any other
/// answer to it holds nothing of the client's.
pub(super) fn failures_of(answers: Vec<ForwardedTemporalEntities>, failing: &[Identifier]) -> impl Iterator<Item = ForwardedTemporalEntities> {
    answers
        .into_iter()
        .filter(|answer| answer.registration_id.as_ref().is_some_and(|registration| failing.contains(registration)))
        .map(|answer| ForwardedTemporalEntities {
            entities: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
            ..answer
        })
}

impl RetrievalRound<'_> {
    /// Refuse the retrieval, which the sources first answered with `outcome` as
    /// `aggregation` asked them, over an Attribute it requests that was recorded
    /// nowhere, as a query is refused.
    ///
    /// # Errors
    ///
    /// The clause 5.7.3.4 `InvalidRequest`, and the classified failure of a
    /// forwarding this broker's own store failed, of expanding a name or of reading
    /// what was recorded here.
    pub(super) async fn refuse_unrecorded(
        self,
        aggregation: RetrievalAggregation,
        outcome: &mut ForwardReadOutcome<ForwardedTemporalEntities>,
    ) -> Result<(), ProblemResponse> {
        let ForwardReadOutcome { results, sources } = outcome;
        if sources.asked.is_empty() {
            return Ok(());
        }
        let answered = results.iter().flat_map(|source| &source.entities);
        let unrecorded = self
            .service
            .unrecorded_attributes(self.target, self.params, self.request.context, answered)
            .await
            .with_instance(self.instance)?;
        let Some(unrecorded) = unrecorded else {
            return Ok(());
        };
        let reach = match aggregation {
            RetrievalAggregation::AsAnswered | RetrievalAggregation::AtHub(AggregationGathering::OverlapsAgain) => HistoryReach::AsAnswered,
            RetrievalAggregation::AtHub(AggregationGathering::EveryInstance) => HistoryReach::Complete(ScopeStanding::LeftOut),
        };
        let asked = RetrievedSources {
            round: self,
            asked: &sources.asked,
            failing: &sources.failing,
            method: unrecorded.method,
        };
        // Clause 5.7.3.4 knows no split entities, so `attrs` always travels.
        let told = NamesTold::of(self.params, SplitEntities::Complete, reach).asked(&sources.asked);
        results.extend(refuse(unrecorded, told, &asked, self.instance).await?);
        Ok(())
    }
}

/// The sources of a retrieval.
struct RetrievedSources<'r> {
    /// How they are asked.
    round: RetrievalRound<'r>,
    /// What they made of the retrieval.
    asked: &'r [AskedSource],
    /// The registrations of those that failed it.
    failing: &'r [Identifier],
    /// The method the Attributes are judged for.
    method: AggrMethod,
}

impl AskableSources for RetrievedSources<'_> {
    async fn ask(&self, attributes: Vec<AttributeName>) -> Result<Judged, ProblemResponse> {
        let round = self.round;
        let judging = round.params.judging_attributes(attributes, self.method);
        let request = ForwardRetrieveRequest {
            client_query: ClientQuery::TemporalRetrieve {
                id: round.request.entity_id,
                params: &judging,
                traversal: TemporalTraversal::WalkedHere,
            },
            reach: SourceReach::Excluding(self.failing),
            entity_map: round.request.entity_map.unnamed(),
            ..round.request
        };
        let judged = round
            .forwarding
            .forward_temporal_retrieve(round.target, request, RefusedAggregate::AskedAgain)
            .await
            .map_err(QueryForwardingError::Federation);
        let judged = forwarding_outcome(judged, round.instance)?;
        Ok(Judged {
            asked: asked_in_all(self.asked, self.failing, judged.sources.asked),
            failures: failures_of(judged.results, &judged.sources.failing).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        ProblemResponse,
        query::forwarding::HistoryReach,
        unrecorded_refusal::{AskableSources, Judged, NamesTold, asked_in_all, refuse},
    };
    use andromeda_federation::{
        asked_source::{AskedSource, Judgement},
        split_entities::SplitEntities,
    };
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, attribute_name::AttributeName, identifier::Identifier};
    use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
    use andromeda_ngsi_ld_request::query::temporal::TemporalQueryParameters;
    use andromeda_temporal::unrecorded_attributes::UnrecordedAttributes;
    use axum::http::Uri;
    use pretty_assertions::assert_eq;
    use std::{future::ready, sync::Mutex};

    fn registration(name: &str) -> Identifier {
        format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
    }

    fn source(name: &str, judgement: Judgement) -> AskedSource {
        AskedSource {
            registration: registration(name),
            declared: None,
            judgement,
        }
    }

    /// Clause 5.7.4.4 removes `attrs` from a split query, and `pick` never
    /// travels, so only a complete query that lists its attributes tells the
    /// sources which ones are requested, and only one for aggregates has them
    /// judge any.
    #[test]
    fn a_source_judges_the_names_it_is_asked_to_aggregate() {
        for (query, split, reach, told) in [
            ("attrs=level", SplitEntities::Complete, HistoryReach::AsAnswered, NamesTold::All),
            (
                "attrs=level",
                SplitEntities::Complete,
                HistoryReach::Complete(ScopeStanding::LeftOut),
                NamesTold::Not,
            ),
            ("attrs=level", SplitEntities::Split, HistoryReach::AsAnswered, NamesTold::Not),
            ("pick=id,level", SplitEntities::Complete, HistoryReach::AsAnswered, NamesTold::Not),
        ] {
            let params: TemporalQueryParameters =
                serde_urlencoded::from_str(&format!("format=aggregatedValues&aggrMethods=max&{query}")).expect("a valid temporal query");
            assert_eq!(NamesTold::of(&params, split, reach), told, "{query} {split:?} {reach:?}");
        }
    }

    /// A source that failed the first request isn't asked again, and says nothing
    /// of an attribute it may have recorded.
    #[test]
    fn a_source_that_failed_stays_among_the_asked() {
        let first = [source("a", Judgement::Accepted), source("b", Judgement::Withheld)];
        let then = vec![source("a", Judgement::Refused)];
        assert_eq!(
            asked_in_all(&first, &[registration("b")], then),
            [source("b", Judgement::Withheld), source("a", Judgement::Refused)]
        );
    }

    /// Sources that each recorded some attributes and refuse a request over any
    /// other.
    struct RecordingSources {
        /// The names each of them recorded.
        recorded: Vec<Vec<String>>,
        /// The names they were asked about, in turn.
        asked: Mutex<Vec<Vec<String>>>,
    }

    impl RecordingSources {
        fn judged(&self, names: &[String]) -> Vec<AskedSource> {
            let judgement = |recorded: &Vec<String>| {
                if names.iter().all(|name| recorded.contains(name)) {
                    Judgement::Accepted
                } else {
                    Judgement::Refused
                }
            };
            self.recorded.iter().map(|recorded| source("a", judgement(recorded))).collect()
        }
    }

    impl AskableSources for RecordingSources {
        fn ask(&self, attributes: Vec<AttributeName>) -> impl Future<Output = Result<Judged, ProblemResponse>> + Send {
            let names: Vec<String> = attributes.iter().map(ToString::to_string).collect();
            let asked = self.judged(&names);
            self.asked.lock().expect("the lock is never poisoned").push(names);
            ready(Ok(Judged { asked, failures: Vec::new() }))
        }
    }

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// The names the sources are asked about, in turn, by a read of `requested`
    /// that finds `unrecorded` accounted for nowhere, when each source recorded one
    /// of the lists of `recorded`, and the name the read is refused over.
    async fn asked_over(requested: &[&str], unrecorded: &[&str], recorded: &[&[&str]], told: bool) -> (Vec<Vec<String>>, Option<String>) {
        let sources = RecordingSources {
            recorded: recorded.iter().map(|names| owned(names)).collect(),
            asked: Mutex::new(Vec::new()),
        };
        let first = sources.judged(&owned(requested));
        let named = |names: &[&str]| names.iter().map(|name| name.parse().expect("a valid name")).collect();
        let judged = UnrecordedAttributes {
            attributes: named(unrecorded),
            requested: named(requested),
            method: AggrMethod::Max,
        };
        let outcome = refuse(judged, told.then_some(first.as_slice()), &sources, &Uri::from_static("/")).await;
        let refused = outcome.err().map(|problem| {
            owned(unrecorded)
                .into_iter()
                .find(|name| format!("{problem:?}").contains(&format!("attribute {name} ")))
                .expect("a named attribute")
        });
        (sources.asked.into_inner().expect("the lock is never poisoned"), refused)
    }

    /// One refusal of several names is of any of them, whichever this broker or
    /// another source recorded: the read is refused over a name every source refuses
    /// alone, and nothing is asked twice.
    #[tokio::test]
    async fn the_attribute_refused_is_one_that_was_recorded_nowhere() {
        for (requested, unrecorded, recorded, told, rounds, refused) in [
            (&["missing"][..], &["missing"][..], &[&[][..]][..], true, &[][..], Some("missing")),
            (&["missing"], &["missing"], &[&[]], false, &[&["missing"][..]], Some("missing")),
            (&["level"], &["level"], &[&["level"]], false, &[&["level"]], None),
            (&["here", "level"], &["level"], &[&["level"]], true, &[&["level"]], None),
            (&["here", "missing"], &["missing"], &[&[]], true, &[&["missing"]], Some("missing")),
            (
                &["here", "level", "load"],
                &["level", "load"],
                &[&["level", "load"]],
                true,
                &[&["level", "load"]],
                None,
            ),
            (
                &["level", "load"],
                &["level", "load"],
                &[&["level"], &["load"]],
                true,
                &[&["level"], &["load"]],
                None,
            ),
            (
                &["level", "missing"],
                &["level", "missing"],
                &[&["level"]],
                true,
                &[&["level"], &["missing"]],
                Some("missing"),
            ),
            (
                &["missing", "level"],
                &["missing", "level"],
                &[&["level"]],
                true,
                &[&["missing"]],
                Some("missing"),
            ),
            (
                &["level", "missing"],
                &["level", "missing"],
                &[&["level"]],
                false,
                &[&["level", "missing"], &["level"], &["missing"]],
                Some("missing"),
            ),
        ] {
            let outcome = asked_over(requested, unrecorded, recorded, told).await;
            let expected = (rounds.iter().map(|names| owned(names)).collect(), refused.map(ToOwned::to_owned));
            assert_eq!(outcome, expected, "{requested:?} {unrecorded:?} {recorded:?} {told}");
        }
    }
}
