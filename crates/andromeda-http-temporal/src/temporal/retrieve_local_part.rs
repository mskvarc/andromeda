//! What this broker holds of the entity a distributed retrieval names (clause
//! 5.7.3.4).

use crate::temporal::{ProblemResponse, ResultInstanceExt, TemporalQueryParameters, retrieve_aggregation::RetrievalRound, whole_range_cut::WholeRangeCut};
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_model::temporal::{
    temporal_document::{TemporalDocument, held_versions::HeldVersions},
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_query::{
    projection::expanded_projection::ExpandedProjection,
    temporal::{owed_instances::OwedInstances, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::query::temporal::admitted::AdmittedTemporalRequest;
use andromeda_temporal::{error::TemporalError, merged_parts::LocalPart, service::TemporalRange};

/// The local part of a retrieved entity.
pub(crate) enum RetrievedLocalPart {
    /// This broker holds no part of it.
    Absent,
    /// The part, as the client asked for it.
    Held(Box<TemporalHistory>),
    /// The part is held, and its instances alone mix what a requested method
    /// cannot combine. Clause 5.7.3.4 aggregates the merge of every part, up
    /// to `lastN` of its instances, so the refusal stands only while no other
    /// part joins this one.
    Refused(TemporalError),
}

impl RetrievedLocalPart {
    /// Whether the aggregation of the merged entity reads the local part.
    pub(crate) const fn membership(&self) -> LocalPart {
        match self {
            RetrievedLocalPart::Absent => LocalPart::Excluded,
            RetrievedLocalPart::Held(_) | RetrievedLocalPart::Refused(_) => LocalPart::Included,
        }
    }

    /// The local part where no other part of the entity is aggregated with it.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a part that cannot be aggregated on its own.
    pub(crate) fn decided_alone(self) -> Result<Option<TemporalHistory>, TemporalError> {
        match self {
            RetrievedLocalPart::Absent => Ok(None),
            RetrievedLocalPart::Held(history) => Ok(Some(*history)),
            RetrievedLocalPart::Refused(error) => Err(error),
        }
    }
}

/// What this broker holds of the retrieved entity.
pub(crate) struct LocalHistory {
    /// The part.
    pub(crate) part: RetrievedLocalPart,
    /// The range of the page it was read on, when that stops short of the window (clause 6.3.10).
    pub(crate) range: Option<TemporalRange>,
    /// The projection the request was read under, when the part was read.
    pub(crate) projection: Option<ExpandedProjection>,
}

/// Whether the part this broker refuses to aggregate alone may be judged beside
/// what the sources of the retrieval of `params` hold: they answered with a part, or
/// may hold the keys of its groups.
fn may_be_judged_with_others(params: &TemporalQueryParameters, source_answers: SourceAnswers) -> bool {
    match source_answers {
        SourceAnswers::Held => true,
        SourceAnswers::Absent | SourceAnswers::Silent => params.groups_by_what_was_in_effect(),
    }
}

impl RetrievalRound<'_> {
    /// `local`, read again over the part of the window the page `cut` is of where its
    /// aggregates reach past it: the next page counts what lies past the end of this
    /// one alone.
    ///
    /// # Errors
    ///
    /// The failures of [`RetrievalRound::local_history`].
    pub(super) async fn over_the_page(self, local: RetrievedLocalPart, cut: Option<&WholeRangeCut>) -> Result<RetrievedLocalPart, ProblemResponse> {
        match (local, cut) {
            (RetrievedLocalPart::Held(history), Some(cut)) if cut.is_passed_by(&history) => {
                Ok(self.local_history(cut.params(), SourceAnswers::Held).await?.part)
            }
            (local, _) => Ok(local),
        }
    }

    /// The versions held here of the instances `answered`, what the sources answered, where the local part is in the entity as `local` says and may lack one.
    ///
    /// # Errors
    ///
    /// The classified failure of reading them.
    pub(super) async fn versions_beside(self, local: LocalPart, answered: &[ForwardedTemporalEntities]) -> Result<HeldVersions, ProblemResponse> {
        match local {
            LocalPart::Included => {}
            LocalPart::Excluded | LocalPart::KeysAlone(_) => return Ok(HeldVersions::default()),
        }
        let parts = answered.iter().flat_map(|answer| &answer.entities).filter_map(TemporalHistory::instances);
        self.service
            .versions_beside_the_part(self.target, self.params, self.reading(), parts)
            .await
            .with_instance(self.instance)
    }

    /// Read the local part of the entity as `params` asks for it, beside what the
    /// sources answered as `source_answers` says.
    ///
    /// Clauses 5.6.12.4 and 5.7.3.4: a local not-found beside a matching
    /// registration is nothing held here, not an error, and an aggregate this
    /// broker's part alone refuses is judged over every part, and grouped by the
    /// keys every part holds.
    ///
    /// # Errors
    ///
    /// The classified failure of the read.
    pub(super) async fn local_history(self, params: &AdmittedTemporalRequest, source_answers: SourceAnswers) -> Result<LocalHistory, ProblemResponse> {
        let read = self
            .service
            .get(self.target, self.request.entity_id, params, self.request.context, source_answers)
            .await;
        let (part, range, projection) = match read {
            Ok(result) => (RetrievedLocalPart::Held(Box::new(result.history)), result.range, Some(result.projection)),
            Err(error) if error.is_not_found() => (RetrievedLocalPart::Absent, None, None),
            Err(error) if error.refuses_the_aggregate() && may_be_judged_with_others(params, source_answers) => {
                (RetrievedLocalPart::Refused(error), None, None)
            }
            Err(error) => return Err(error).with_instance(self.instance),
        };
        Ok(LocalHistory { part, range, projection })
    }
}
