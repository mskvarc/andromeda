//! The sources a temporal query is sent to, each with the part of it its
//! registration covers (clause 4.3.6.3), and the ones it is not sent to.
//!
//! Clause 5.7.4.4 refuses a temporal `q` that follows a Relationship, and
//! `temporal_linked_retrieval` serves one beside a `join`. So the `q` goes to a
//! source that advertises the extension, with the `join` it is read under, and to
//! no other, which would answer 400. What the others hold is missing from the
//! answer, and a warning names them (clause 6.3.17): asked without the `q` they
//! would answer every Entity they hold for this broker to judge. Under
//! `splitEntities` the `q` waits here for the parts and no source is left out.

use crate::{
    FederationService,
    answer_standing::AnswerStanding,
    dropped_entities::DroppedEntities,
    error::FederationError,
    forwarded_query::client_query::ClientQuery,
    forwarding_url::build_temporal_query_url,
    read_fan_out::{ForwardedRead, SourceAnswer, expand_registration_targets},
    received_temporal_answer::{InstanceFiltering, ReceivedTemporalAnswer},
    registration_narrowing::{Narrowing, get_reads},
    source_paging::SourcePaging,
    source_read_warning::SourceReadWarning,
    split_entities::SplitEntities,
    temporal_answer_reading::ReadTemporalEntity,
};
use andromeda_extensions::enabled::Extension;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_query::filter::Filter;
use tracing::warn;

/// Whom a temporal query is sent to.
pub(crate) struct TemporalTargets {
    /// The reads each registration's source is sent.
    pub(crate) asked: Vec<(ContextSourceRegistration, ForwardedRead)>,
    /// The registrations covering a part of the query whose source does not
    /// follow the Relationships of its `q`.
    pub(crate) unasked: Vec<ContextSourceRegistration>,
}

impl FederationService {
    /// The reads `registrations` are sent of the query `narrowing` narrows, or
    /// those that read on where `paging` says a source's answer goes on.
    ///
    /// Whether a source follows a Relationship is asked of its identity (clause
    /// 5.15.1), and only for a `q` that follows one.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::JsonLd`] when a client type or attribute
    /// cannot be expanded against the request context, and
    /// [`FederationError::Query`] when a name in the client's query cannot.
    pub(crate) async fn temporal_targets(
        &self,
        registrations: Vec<ContextSourceRegistration>,
        narrowing: &Narrowing<'_>,
        paging: SourcePaging<'_>,
        hops: ForwardedHops,
    ) -> Result<TemporalTargets, FederationError> {
        let mut targets = TemporalTargets {
            asked: Vec::with_capacity(registrations.len()),
            unasked: Vec::new(),
        };
        for registration in registrations {
            let reads = match paging.linked_reads(&registration.id) {
                Some(linked) => linked,
                None => self
                    .registration_queries(&registration, narrowing)
                    .await?
                    .into_reads(|query| get_reads(&registration, query, build_temporal_query_url)),
            };
            if !reads.is_empty() && hops == ForwardedHops::Followed && !self.follows_temporal_hops(&registration).await {
                targets.unasked.push(registration);
            } else {
                expand_registration_targets(registration, reads, &mut targets.asked);
            }
        }
        Ok(targets)
    }

    /// Whether the source of `registration` says it follows a Relationship over a
    /// history.
    async fn follows_temporal_hops(&self, registration: &ContextSourceRegistration) -> bool {
        self.source_configuration(registration).await.advertises(Extension::TemporalLinkedRetrieval)
    }
}

/// Whether the `q` a temporal source is sent follows a Relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForwardedHops {
    /// It follows one.
    Followed,
    /// It follows none, or stays here for the merged entities.
    None,
}

impl ForwardedHops {
    /// What the `q` of `client` asks of a source under `split`.
    pub(crate) fn of(client: ClientQuery<'_>, split: SplitEntities) -> ForwardedHops {
        match split {
            SplitEntities::Complete if client.q().is_some_and(Filter::contains_linked_hop) => ForwardedHops::Followed,
            SplitEntities::Complete | SplitEntities::Split => ForwardedHops::None,
        }
    }
}

/// The answer of `registration`, whose source is not asked because it would
/// refuse the `q`: none, and the warning that says so.
pub(crate) fn unasked_answer(registration: ContextSourceRegistration) -> SourceAnswer<ReceivedTemporalAnswer<ReadTemporalEntity>> {
    let mode = registration.access.mode.unwrap_or_default();
    let warning = SourceReadWarning::HopsNotServed {
        registration: &registration.id,
    }
    .into_warning();
    warn!(registration = %registration.id, "a temporal q that follows a Relationship is not sent to a context source without temporalLinkedRetrieval");
    SourceAnswer {
        mode,
        standing: AnswerStanding::NoAnswer,
        entry: Some(ReceivedTemporalAnswer {
            registration_id: Some(registration.id.clone()), // clone: the entry and the answer each name the registration
            mode,
            naming: Box::new(ContextSpec::none()),
            entities: Vec::new(),
            warnings: vec![warning],
            dropped: DroppedEntities::default(),
            linked_map: None,
            partial_pages: Vec::new(),
            late: Vec::new(),
            filtering: InstanceFiltering::AtTheSource,
            held: Vec::new(),
        }),
        registration: registration.id,
    }
}
