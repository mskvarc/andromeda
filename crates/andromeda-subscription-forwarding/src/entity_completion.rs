//! Completing the part a source notified of an entity that may be split
//! (clause 5.8.6).
//!
//! The parts of the other holders are read as a distributed retrieval of the
//! entity reads them, and merged with the notified one the way it merges its
//! sources (clause 4.5.5). The sender is not asked, since it supplied its part.

use crate::{
    error::SubscriptionForwardingError,
    forwarding_invariant::ForwardingInvariant,
    received_entity::NotifiedPart,
    service::SubscriptionForwardingService,
};
use andromeda_entity::{error::EntityError, query::retrieval::RetrievalNarrowing};
use andromeda_federation::{
    entity_result::merge_retrieve_results,
    forwarded_query::client_query::ClientQuery,
    outcome::ForwardedEntities,
    request::{CsrModeFilter, EntityMapInUse, ForwardRetrieveRequest, TriggeringRequest},
    source_reach::SourceReach,
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_expansion::received_state::ReceivedDocument;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
use andromeda_ngsi_ld_query::projection::instance_system_times::InstanceSystemTimes;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_ngsi_ld_request::entity::GetEntityParams;
use tracing::{debug, warn};

impl SubscriptionForwardingService {
    /// Complete one entity of the notification from this broker and from every
    /// other holder (clause 5.8.6 split entities), on the model.
    ///
    /// The sender reports the deletion of its own part, and clause 5.8.6 has the
    /// subscriber notified of the merged entity. That one stands while another
    /// holder returns it, so the deletion then leaves the copy, and with it an
    /// entity the sender reported nothing else of.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read this broker's copy, to match the other
    /// holders and to ask them, and the invariant that a merge of at least one
    /// part yields an entity.
    pub(crate) async fn reassemble_entity(
        &self,
        part: ReceivedDocument,
        sender: &Identifier,
        context: &ContextSpec,
    ) -> Result<Option<ReceivedDocument>, SubscriptionForwardingError> {
        let NotifiedPart { version, deletions, previous } = match NotifiedPart::of(part) {
            Ok(part) => part,
            Err(refusal) => {
                warn!(%refusal, "inbound notification carried a part that cannot be completed");
                return Ok(None);
            }
        };
        let id = version.state.id();
        let narrowing = RetrievalNarrowing {
            entity_type: None,
            attrs: &[],
            sys_attrs: SysAttrsInclusion::Strip,
            dataset_ids: &[],
            projection: None,
            // The local copy is merged with the relayed part and every other
            // holder's, which orders instances by `modifiedAt` (clause 4.5.5.3).
            instance_times: InstanceSystemTimes::Needed,
        };
        let local = match self.entity_query.read_held(&self.live_target, id, &narrowing, context).await {
            Ok(held) => Some(held),
            Err(EntityError::NotFound { .. }) => None,
            Err(error) => return Err(error.into()),
        };
        // The whole entity is wanted from every other holder: no parameter of
        // a retrieval narrows what the re-assembly completes the part with.
        let whole_entity = GetEntityParams::default();
        let request = ForwardRetrieveRequest {
            entity_id: id,
            reach: SourceReach::AllBut(sender),
            client_query: ClientQuery::EntityRetrieve { id, params: &whole_entity },
            context,
            triggering: TriggeringRequest::default(),
            mode_filter: CsrModeFilter::All,
            entity_map: EntityMapInUse::None,
        };
        let matched = self.federation.match_retrieve(&self.live_target, &request).await?;
        let remote = self
            .federation
            .forward_retrieve(&self.live_target, request, matched.into_registrations())
            .await?;
        // The received part is the base; the local copy and the other holders
        // are folded in the way a distributed retrieval merges its sources.
        let mut sources = Vec::with_capacity(remote.results.len() + 1);
        if let Some(local) = local {
            sources.push(ForwardedEntities {
                registration_id: None,
                mode: ForwardingMode::Inclusive,
                entities: vec![local],
                warnings: Vec::new(),
                linked_map: None,
            });
        }
        sources.extend(remote.results);
        let still_held = sources.iter().any(|source| !source.entities.is_empty());
        let mut version = version;
        if still_held && version.system_times.deleted_at.take().is_some() && version.state.attributes().is_empty() && deletions.is_empty() {
            debug!(entity = %version.state.id(), "a source deleted its part of an entity another holder still has");
            return Ok(None);
        }
        let merged = merge_retrieve_results(Some(version), sources).ok_or(ForwardingInvariant::MergeProducedNothing)?;
        Ok(Some(NotifiedPart::completed(merged, deletions, previous)))
    }
}
