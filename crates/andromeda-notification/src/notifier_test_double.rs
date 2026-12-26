//! The ports a notifier is built on, as doubles for tests of what it decides
//! before it reads anything: a subscription store that records every slot it
//! is asked for and refuses each, a subscription store that holds nothing, and
//! an entity store that holds nothing.

use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::{dispatch::TransportDispatcher, http::config::HttpTransportConfig, mqtt::config::MqttPoolConfig};
use andromeda_entity::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    error::EntityError,
    port::{
        entity_state_reader::EntityStateReader,
        entity_system_times_reader::EntitySystemTimesReader,
        linked_target::{ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads},
        query::{EntityQueryStore, PageOutcome, PageRead},
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
    },
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    filter::language_targeting::LanguageTargeting,
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand, read_through::ReadThrough},
    page_window::PageWindow,
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_subscription::{
    error::SubscriptionError,
    notification_slot::{DeliveryStamps, NotificationSlot, NotificationSlotGate, Suppression},
    outcome_tally::OutcomeTally,
    store::{interval_schedule::IntervalSchedule, notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup},
    stored_subscription::StoredSubscription,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::{StreamExt, stream};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// A subscription store that records the gate of every slot it is asked for
/// and answers each as suppressed, so a notifier that reaches its claim stops
/// there, and accepts every outcome written to it.
#[derive(Default)]
pub(crate) struct ClaimRecordingStore {
    claims: Mutex<Vec<(Identifier, NotificationSlotGate)>>,
}

impl ClaimRecordingStore {
    /// The slots asked for so far, in the order they were asked for.
    pub(crate) fn claims(&self) -> Vec<(Identifier, NotificationSlotGate)> {
        self.claims.lock().expect("the claim record is never poisoned").clone()
    }
}

#[async_trait]
impl NotificationAccounting for ClaimRecordingStore {
    async fn claim_notification_slot(
        &self,
        _target: &ContextTarget,
        id: &Identifier,
        gate: NotificationSlotGate,
    ) -> Result<NotificationSlot, SubscriptionError> {
        self.claims.lock().expect("the claim record is never poisoned").push((id.clone(), gate));
        Ok(NotificationSlot::Suppressed(Suppression::Windowed(DeliveryStamps::default())))
    }

    async fn record_outcomes(&self, _target: &ContextTarget, _id: &Identifier, _tally: OutcomeTally) -> Result<(), SubscriptionError> {
        Ok(())
    }
}

/// A subscription store holding no subscription: none to read back, and none
/// due.
pub(crate) struct NoSubscriptions;

#[async_trait]
impl SubscriptionLookup for NoSubscriptions {
    async fn get(&self, _target: &ContextTarget, _id: &Identifier) -> Result<Option<StoredSubscription>, SubscriptionError> {
        Ok(None)
    }

    async fn list_active(&self, _target: &ContextTarget) -> Result<Vec<StoredSubscription>, SubscriptionError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl IntervalSchedule for NoSubscriptions {
    async fn find_due_interval_subscriptions(&self, _target: &ContextTarget, _cutoff: DateTime<Utc>) -> Result<Vec<StoredSubscription>, SubscriptionError> {
        Ok(Vec::new())
    }

    async fn next_interval_due(&self, _target: &ContextTarget, _cutoff: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, SubscriptionError> {
        Ok(None)
    }

    async fn record_interval_tick(&self, _target: &ContextTarget, _id: &Identifier, _cutoff: DateTime<Utc>) -> Result<(), SubscriptionError> {
        Ok(())
    }
}

/// An entity store holding no entity, read through every entity port a
/// notifier reads.
pub(crate) struct NoEntities;

#[async_trait]
impl EntityStateReader for NoEntities {
    async fn get(&self, _target: &ContextTarget, _id: &Identifier) -> Result<Option<Arc<EntityState>>, EntityError> {
        Ok(None)
    }
}

#[async_trait]
impl RetrievedEntityReader for NoEntities {
    async fn get_batch(&self, _target: &ContextTarget, _ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        Ok(HashMap::new())
    }

    async fn get_with_sys_attrs(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _returned: &ReturnedAttributes<'_>,
        _instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        Ok(None)
    }
}

#[async_trait]
impl EntitySystemTimesReader for NoEntities {
    async fn get_sys_attrs_batch(&self, _target: &ContextTarget, _ids: &[Identifier]) -> Result<HashMap<Identifier, SysAttrsSnapshot>, EntityError> {
        Ok(HashMap::new())
    }
}

#[async_trait]
impl EntityQueryStore for NoEntities {
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        Ok(PageHeads {
            heads: Vec::new(),
            total_count: None,
            read_through: ReadThrough::EveryMatch,
        })
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _heads: &[PageHead],
        _instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        Ok(stream::empty().boxed())
    }

    async fn query_page(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        window: &PageWindow,
        count: CountPolicy,
        instance_times: InstanceSystemTimes,
    ) -> Result<PageOutcome, EntityError> {
        let heads = self.query_heads(target, compiled, &window.with_lookahead(), count).await?;
        PageRead::of_heads(self, target, compiled, window, heads, instance_times)
            .await
            .map(PageOutcome::Settled)
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        Ok(Vec::new())
    }

    async fn linked_targets(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, EntityError> {
        Ok(ListedTargets::default())
    }
}

/// A JSON-LD engine that never fetches a remote context.
pub(crate) fn offline_engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds")
}

/// The dispatcher every transport binding is reached through, with the
/// default configuration.
pub(crate) fn transport() -> Arc<TransportDispatcher> {
    Arc::new(TransportDispatcher::new(HttpTransportConfig::default(), MqttPoolConfig::default()).expect("the dispatcher builds"))
}

/// The entity query service answering queries from `query_store` and
/// reading no entity, under the default request limits.
pub(crate) fn entity_query(query_store: Arc<dyn EntityQueryStore>) -> Arc<EntityQueryService> {
    entity_query_beside(query_store, None)
}

/// The service of [`entity_query`], reading the linked entities it does not store
/// from `sources`.
pub(crate) fn entity_query_beside(query_store: Arc<dyn EntityQueryStore>, sources: Option<Arc<dyn RemoteLinkedEntitySource>>) -> Arc<EntityQueryService> {
    Arc::new(
        EntityQueryService::builder()
            .retrieved_entities(Arc::new(NoEntities))
            .query_store(query_store)
            .engine(offline_engine())
            .spatial(SpatialAcceleration::StoreVerified)
            .tenant(TenantRef::UnnamedDefault)
            .remote_linked(sources)
            .geo_admission(GeoQueryAdmission::new(
                geometry_census_limits(&RequestLimitsConfig::default()),
                NearDistanceBand::Refused,
            ))
            .language_targeting(LanguageTargeting::Specification)
            .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
            .build(),
    )
}
