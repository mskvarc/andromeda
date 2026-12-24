//! Reading the Context Sources of a filtered temporal query past their first answer
//! (clauses 5.7.4.4, 5.16.1.4 and 6.3.10).
//!
//! Clause 5.7.4.4 selects an Entity by the instances it has in the interval of the
//! query, once. A pass over the rest of the interval that asked with the filter again
//! would select by the rest, and an Entity that met the filter in the first pass alone
//! would end there. A source that stops short of the end of a filtered answer is
//! therefore read whole before anything is stored: it is asked for the history of the
//! Entities it selects without the filter, and what the filter leaves out of the
//! instances of the Attributes it names is judged over all of that source's part.
//!
//! One that leads no further before that is left with what it answered and the warning
//! that reports it, as without a filter.
//!
//! It is held to `federation.query.max_instances` (clause 4.12), as the sources of a
//! split query with a filter are.

use crate::{
    error::SnapshotError,
    executor::{
        SnapshotExecutor,
        execution_failure::ExecutionFailure,
        source_instance_walk::{SourceInstanceWalk, refuse_unpositioned},
        source_pass::{SourcePass, forwarded_outcome, forwarded_request},
        source_shortfall::SourceShortfall,
        temporal_capture::{TemporalCapture, capture_refused},
        temporal_failure::{TemporalStep, temporal_failure},
    },
};
use andromeda_federation::{
    dataset_keeping::DatasetKeeping,
    instance_budget::InstanceBudget,
    outcome::{ForwardReadOutcome, ForwardedTemporalEntities},
    result_budget::ResultBudget,
    source_paging::{HistoryBudget, SourcePaging},
    source_reach::SourceReach,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::snapshot::ExecutionResultDetails;
use andromeda_ngsi_ld_query::temporal::scope_standing::ScopeStanding;
use andromeda_temporal::query_reading::QueryReading;
use std::borrow::Cow;

impl SnapshotExecutor {
    /// Read the sources that cut their answer in `pass` short to the end of the window
    /// where the query has a filter. `pass` holds the whole of their parts then, as the
    /// filter leaves them, and `sources` asks them no further. The failed sources met
    /// are recorded in `shortfall`.
    ///
    /// Returns the query's failure, or `None` once they are read: the sources hold more
    /// than a limit admits, one names no instant to read it on from, the forwarding failed
    /// in this broker's own store, or a part cannot be judged.
    ///
    /// # Errors
    ///
    /// Returns a transient failure judging a part met, on which the preparation
    /// restarts.
    pub(super) async fn read_out_filtered(
        &self,
        capture: &TemporalCapture<'_>,
        pass: &mut SourcePass,
        sources: &mut SourceInstanceWalk,
        shortfall: &mut SourceShortfall,
    ) -> Result<Option<ExecutionResultDetails>, SnapshotError> {
        if !capture.params.filters_merged_entities() {
            return Ok(None);
        }
        let registrations = pass.cut_short(sources.direction());
        if registrations.is_empty() {
            return Ok(None);
        }
        let forwarding = &self.sources.forwarding;
        let entities = ResultBudget::new(forwarding.result_limits());
        let instances = InstanceBudget::new(forwarding.max_query_instances());
        let paging = SourcePaging::WalkHistory {
            budget: HistoryBudget {
                entities: &entities,
                instances: &instances,
            },
            scope: ScopeStanding::Kept,
        };
        let asked = DatasetKeeping::of(capture.params, capture.split).asked(Cow::Borrowed(capture.params));
        let request = forwarded_request(capture, (&asked, capture.split), paging, SourceReach::Among(&registrations));
        let forwarded = forwarding.forward_temporal_query(&self.sources.live_target, request).await;
        let ForwardReadOutcome {
            results: answers,
            sources: matched,
        } = match forwarded_outcome(capture, forwarded) {
            Ok(outcome) => outcome,
            Err(failure) => return Ok(Some(failure)),
        };
        shortfall.record(answers.iter().flat_map(|answer| &answer.warnings));
        let temporal = &self.sources.temporal;
        let reading = QueryReading {
            context: capture.context,
            language_targeting: temporal.language_targeting(),
        };
        // A source that failed to say what it selects, or whose filter can't be judged
        // here, keeps its first answer, and the shortfall reports it.
        let (whole, answered_first): (Vec<_>, Vec<_>) = answers.into_iter().enumerate().partition(|(place, _)| matched.unfiltered.contains(place));
        let mut whole: Vec<ForwardedTemporalEntities> = whole.into_iter().map(|(_, answer)| answer).collect();
        if let Err(refusal) = refuse_unpositioned(&whole) {
            return Ok(Some(capture_refused(capture, &ExecutionFailure::SourceWalkRefused(refusal))));
        }
        for answer in &mut whole {
            let narrowed = temporal
                .narrow_as_its_holder(&self.sources.live_target, capture.params, reading, &mut answer.entities)
                .await;
            if let Err(error) = narrowed {
                return temporal_failure(error, TemporalStep::Query).map(Some);
            }
        }
        let mut again = whole;
        again.extend(answered_first.into_iter().map(|(_, answer)| answer));
        let failed: Vec<Identifier> = matched.failing.into_iter().chain(matched.refusing).collect();
        let mut answers = read_again(pass.take_answers_of(&registrations), again, &failed);
        let mut walk = SourceInstanceWalk::new(capture.interval, capture.timeproperty(), capture.params.last_n);
        walk.trim(&mut answers);
        pass.hold_read_out(answers);
        sources.take_over(&registrations, walk);
        Ok(None)
    }
}

/// What the capture holds of the sources that answered `first` and, read again,
/// `again`: the second answer of each, and the first of one that `failed` to be read
/// again, which is complete as far as it reaches.
fn read_again(first: Vec<ForwardedTemporalEntities>, mut again: Vec<ForwardedTemporalEntities>, failed: &[Identifier]) -> Vec<ForwardedTemporalEntities> {
    let of_a_failed = |answer: &ForwardedTemporalEntities| answer.registration_id.as_ref().is_some_and(|registration| failed.contains(registration));
    again.retain(|answer| !of_a_failed(answer));
    again.extend(first.into_iter().filter(of_a_failed));
    again
}

#[cfg(test)]
mod tests {
    use crate::executor::{
        filtered_histories::read_again,
        history_fixture::{answer, vehicle},
    };
    use andromeda_federation::outcome::ForwardedTemporalEntities;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use pretty_assertions::assert_eq;

    fn registration(name: &str) -> Identifier {
        format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
    }

    /// What the source of the registration `name` answers: vehicle 1 on `days`, or no
    /// vehicle without one.
    fn answered(name: &str, days: &[u32]) -> ForwardedTemporalEntities {
        let vehicles = if days.is_empty() {
            Vec::new()
        } else {
            vec![vehicle(1, "Vehicle", days, false)]
        };
        ForwardedTemporalEntities {
            registration_id: Some(registration(name)),
            ..answer(vehicles)
        }
    }

    /// Clause 6.3.17 answers a query without what a failed source holds, which is not
    /// the page it had answered before it failed.
    #[test]
    fn a_source_that_fails_to_be_read_again_keeps_the_page_it_answered() {
        let first = vec![answered("a", &[1]), answered("b", &[1, 2]), answered("b", &[3])];
        let again = vec![answered("a", &[1, 2, 3]), answered("b", &[])];
        let held: Vec<(Option<Identifier>, usize)> = read_again(first, again, &[registration("b")])
            .into_iter()
            .map(|answer| (answer.registration_id, answer.entities.iter().map(TemporalHistory::instance_count).sum()))
            .collect();
        let (a, b) = (Some(registration("a")), Some(registration("b")));
        assert_eq!(held, [(a, 3), (b.clone(), 2), (b, 1)]);
    }
}
