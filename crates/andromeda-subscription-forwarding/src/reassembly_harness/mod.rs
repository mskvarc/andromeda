//! A broker's distributed subscription side wired to in-memory doubles, for
//! tests of what it does with a notification posted under a forwarded copy's
//! identifier, and with the lifecycle of the local subscription.
//!
//! The scene holds one local subscription delivering to an `http://` endpoint
//! that a loopback receiver serves, so what the subscriber is sent is read off
//! the requests that receiver recorded, the entities this broker holds, the
//! mappings of the copy a source holds, and the registrations through which
//! the other holders of an entity are found.

pub(crate) mod answering_source;
pub(crate) mod detached_steps;
pub(crate) mod forwarding_maps;
pub(crate) mod held_entities;
pub(crate) mod held_moment;
pub(crate) mod inert_ports;
pub(crate) mod recording_router;
pub(crate) mod recording_subscriptions;
mod redirect_scene;
pub(crate) mod scripted_answers;
pub(crate) mod scripted_registrations;
pub(crate) mod stored_forms;
pub(crate) mod subscribing_source;

use crate::{
    copy_members::CopyMember,
    copy_sender::CopySender,
    error::SubscriptionForwardingError,
    inbound::Inbound,
    reassembly_harness::{
        detached_steps::DetachedSteps,
        forwarding_maps::ForwardingMaps,
        held_entities::HeldEntities,
        held_moment::HeldMoment,
        inert_ports::{AcceptingEndpoints, NoLocalTypes, offline_engine},
        recording_router::RecordingRouter,
        recording_subscriptions::RecordingSubscriptions,
        scripted_registrations::{ScriptedRegistrations, sender_of},
        stored_forms::{stored_companion, stored_subscription},
    },
    receiver::ReceiverEndpoint,
    service::SubscriptionForwardingService,
    withdrawal_ledger::WithdrawalLedger,
};
use andromeda_configuration::schema::{
    federation::{
        FederationConfig,
        query::{FederatedQueryConfig, SplitEntitiesDefault},
    },
    request_limits::RequestLimitsConfig,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::{dispatch::TransportDispatcher, http::config::HttpTransportConfig, mqtt::config::MqttPoolConfig};
use andromeda_entity::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_federation::{FederationService, federation_settings::FederationSettings, local_source::LocalSource};
use andromeda_http_headers::via::Via;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{context_source_alias::ContextSourceAlias, identifier::Identifier};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_number::json_value::json_text::json_text;
use andromeda_ngsi_ld_query::{
    filter::language_targeting::LanguageTargeting,
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
};
use andromeda_registration::{
    removal_hook::RegistrationRemovalHook,
    store::{registration_directory::RegistrationDirectory, registration_routing::RegistrationRouting, removed_registration::RemovedRegistration},
};
use andromeda_subscription::{
    csource::CsrSubscriptionVariant,
    error::SubscriptionError,
    filter_admission::SubscriptionFilterAdmission,
    forwarding_hook::{ForwardedCopy, SubscriptionForwardingHook},
    lifecycle::SubscriptionService,
    subscription_admission::SubscriptionAdmission,
};
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use enumset::EnumSet;
use sonic_rs::Value;
use std::{sync::Arc, time::Duration};
use url::Url;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

/// The vocabulary a context-free name expands under (clause 5.5.7: the default
/// context), which is how a source spells an entity under the core context.
const DEFAULT_CONTEXT: &str = "https://uri.etsi.org/ngsi-ld/default-context/";

/// How long a placement holds its claim before the claim counts as abandoned.
/// A test ends a lease by hand rather than by waiting it out.
const PLACEMENT_LEASE: Duration = Duration::from_secs(60);

/// The expanded IRI the default context gives `name`, leaked so a `json!`
/// member name can borrow it past the statement that builds it.
pub(crate) fn default_iri(name: &str) -> &'static str {
    format!("{DEFAULT_CONTEXT}{name}").leak()
}

/// The `contextSourceAlias` the broker of a scene answers to.
pub(crate) const OWN_ALIAS: &str = "andromeda-test";

/// The `Via` chain of `hops`, each a pseudonym.
pub(crate) fn chain_of(hops: &[&str]) -> Option<Via> {
    let elements: Vec<String> = hops.iter().map(|hop| format!("1.1 {hop}")).collect();
    Via::from_elements(&elements).expect("readable hops")
}

/// The patience of a scene whose requests are to see their steps end.
const LONGER_THAN_ANY_TEST: Duration = Duration::from_secs(60);

/// What one scene holds beyond the local subscription's endpoint.
#[derive(Default)]
pub(crate) struct SceneSpec {
    /// Members of the stored local subscription that replace the defaults, as
    /// an object; absent for none.
    pub(crate) subscription_members: Value,
    /// The entities the broker holds.
    pub(crate) held: Vec<EntityState>,
    /// Where the broker reads the linked entities of a join it does not hold, absent
    /// for nowhere.
    pub(crate) linked_source: Option<Arc<dyn RemoteLinkedEntitySource>>,
    /// The registrations a retrieval of a split entity finds holders through.
    pub(crate) registrations: Vec<ContextSourceRegistration>,
    /// The `information` of the registration of the source that sends the
    /// notifications, as an array; absent for every `Vehicle`.
    pub(crate) sender_information: Value,
    /// How many of the first registration queries fail.
    pub(crate) registration_failures: usize,
    /// The copies of the local subscription the sources hold.
    pub(crate) copies: Vec<ForwardedCopy>,
    /// The members each of those sources holds in its copy.
    pub(crate) held_members: EnumSet<CopyMember>,
    /// Whether the store holds the companion the mappings link.
    pub(crate) companion: StoredCompanion,
    /// What the deployment defaults `splitEntities` to, absent for complete
    /// entities.
    pub(crate) split_default: Option<SplitEntitiesDefault>,
    /// The endpoint the local subscription notifies, absent for the one the
    /// scene's receiver serves.
    pub(crate) notified: Option<String>,
    /// How long a request waits for the sources, absent for longer than any test
    /// takes.
    pub(crate) patience: Option<Duration>,
}

/// Whether the store holds the companion the mappings link to the local
/// subscription.
#[derive(Default)]
pub(crate) enum StoredCompanion {
    /// The store holds it.
    #[default]
    Held,
    /// It was deleted underneath its mapping.
    Missing,
}

/// The distributed subscription side under test and the doubles around it.
pub(crate) struct ReassemblyScene {
    /// The service under test.
    service: Arc<SubscriptionForwardingService>,
    /// What runs the steps of the service.
    steps: Arc<DetachedSteps>,
    /// The subscription store, which counts slots claimed and outcomes recorded.
    subscriptions: Arc<RecordingSubscriptions>,
    /// The mappings and the ledgers of what is owed.
    maps: Arc<ForwardingMaps>,
    /// The platform route, which notes every identifier routed and forgotten.
    router: Arc<RecordingRouter>,
    /// The registrations, which a test can change or make unreadable.
    registrations: Arc<ScriptedRegistrations>,
    /// The waits between the attempts at the source a registration named before.
    left_copy_waits: Arc<HeldMoment>,
    /// The loopback receiver the local subscription's endpoint names.
    receiver: MockServer,
    /// The endpoint of the local subscription, which the receiver serves.
    endpoint: String,
    /// How many of the receiver's recorded requests `delivered` has returned.
    returned: usize,
}

/// The identifier `text` names.
pub(crate) fn identifier(text: &str) -> Identifier {
    text.parse().expect("a valid identifier")
}

/// The local subscription.
pub(crate) fn local_subscription() -> Identifier {
    identifier("urn:ngsi-ld:Subscription:local")
}

/// The copy of the local subscription a source holds.
pub(crate) fn copy_subscription() -> Identifier {
    identifier("urn:ngsi-ld:Subscription:copy")
}

/// The registration of the source that holds the copy and sends its
/// notifications.
pub(crate) fn sender_registration() -> Identifier {
    identifier("urn:ngsi-ld:ContextSourceRegistration:sender")
}

/// The companion subscription mirroring the local one.
pub(crate) fn companion_subscription() -> Identifier {
    identifier("urn:ngsi-ld:Subscription:companion")
}

/// A forwarding service choosing among the registrations `store` holds, with
/// no Entity held locally and only embedded contexts resolved, `splitEntities`
/// defaulting to `split_default`.
fn federation_over(store: &Arc<ScriptedRegistrations>, split_default: SplitEntitiesDefault) -> FederationService {
    let config = FederationConfig {
        query: FederatedQueryConfig {
            split_entities: split_default,
            ..FederatedQueryConfig::default()
        },
        ..FederationConfig::default()
    };
    FederationService::new(
        Arc::clone(store) as Arc<dyn RegistrationDirectory>,
        Arc::clone(store) as Arc<dyn RegistrationRouting>,
        store.census(),
        Arc::new(NoLocalTypes),
        offline_engine(),
        LocalSource::new(
            ContextSourceAliases::new(ContextSourceAlias::new(OWN_ALIAS).expect("a valid alias")),
            TenantRef::UnnamedDefault,
        ),
        &FederationSettings::configured(config, &RequestLimitsConfig::default()).expect("the settings hold"),
    )
    .expect("the federation service builds")
}

/// The entity queries over what is `held` locally, the linked entities it lacks read
/// from `linked_source`.
fn entity_query_over(held: Arc<HeldEntities>, linked_source: Option<Arc<dyn RemoteLinkedEntitySource>>) -> EntityQueryService {
    EntityQueryService::builder()
        .retrieved_entities(held.clone())
        .query_store(held)
        .engine(offline_engine())
        .spatial(SpatialAcceleration::StoreVerified)
        .tenant(TenantRef::UnnamedDefault)
        .remote_linked(linked_source)
        .geo_admission(GeoQueryAdmission::new(
            geometry_census_limits(&RequestLimitsConfig::default()),
            NearDistanceBand::Refused,
        ))
        .language_targeting(LanguageTargeting::Specification)
        .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
        .build()
}

impl ReassemblyScene {
    /// The scene `spec` describes.
    pub(crate) async fn start(spec: SceneSpec) -> ReassemblyScene {
        let SceneSpec {
            subscription_members,
            held,
            linked_source,
            registrations,
            sender_information,
            registration_failures,
            copies,
            held_members,
            companion,
            split_default,
            notified,
            patience,
        } = spec;
        let receiver = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(204)).mount(&receiver).await;
        let endpoint = notified.unwrap_or_else(|| format!("{}/subscriber", receiver.uri()));
        let local = stored_subscription(&subscription_members, &endpoint);
        let stored = match companion {
            StoredCompanion::Held => vec![local, stored_companion()],
            StoredCompanion::Missing => vec![local],
        };
        let subscriptions = Arc::new(RecordingSubscriptions::holding(stored));
        let maps = Arc::new(ForwardingMaps::new(
            local_subscription(),
            sender_registration(),
            copy_subscription(),
            companion_subscription(),
            copies,
            held_members,
        ));
        let router = Arc::new(RecordingRouter::default());
        let transport = TransportDispatcher::new(HttpTransportConfig::default(), MqttPoolConfig::default()).expect("the dispatcher builds");
        let csource_subscriptions = SubscriptionService::new(
            subscriptions.clone(),
            subscriptions.clone(),
            Arc::new(SubscriptionAdmission::new(
                offline_engine(),
                CsrSubscriptionVariant::new(offline_engine()),
                Arc::new(AcceptingEndpoints),
                SubscriptionFilterAdmission {
                    geo_q: GeoQueryAdmission::new(geometry_census_limits(&RequestLimitsConfig::default()), NearDistanceBand::Refused),
                    q_complexity: filter_complexity_limits(&RequestLimitsConfig::default()),
                    language_targeting: LanguageTargeting::Specification,
                },
            )),
            None,
        );
        let held = Arc::new(HeldEntities::new(held));
        let store = Arc::new(ScriptedRegistrations::new(registrations, sender_of(&sender_information), registration_failures));
        let federation = federation_over(&store, split_default.unwrap_or(SplitEntitiesDefault::Complete));
        let entity_query = entity_query_over(held, linked_source);
        let steps = Arc::new(DetachedSteps::new(patience.unwrap_or(LONGER_THAN_ANY_TEST)));
        let left_copy_waits = Arc::new(HeldMoment::default());
        let service = SubscriptionForwardingService::builder()
            .live_target(ContextTarget::Live)
            .receiver(ReceiverEndpoint::from_advertised(&Url::parse("http://broker.example:1056").expect("a valid origin")).expect("a hierarchical origin"))
            .tenant(TenantRef::UnnamedDefault)
            .lookup(subscriptions.clone())
            .accounting(subscriptions.clone())
            .csource_subscriptions(Arc::new(csource_subscriptions))
            .mappings(maps.clone())
            .redirects(maps.clone())
            .withdrawals(maps.clone())
            .left_copy_delay(left_copy_waits.clone())
            .worklist(maps.clone())
            .comparisons(maps.clone())
            .router(router.clone())
            .directory(store.clone())
            .routing(store.clone())
            .federation(Arc::new(federation))
            .entity_query(Arc::new(entity_query))
            .transport(Arc::new(transport))
            .engine(offline_engine())
            .placement_lease(PLACEMENT_LEASE)
            .steps(steps.clone())
            .build();
        ReassemblyScene {
            service: Arc::new(service),
            steps,
            subscriptions,
            maps,
            router,
            registrations: store,
            left_copy_waits,
            receiver,
            endpoint,
            returned: 0,
        }
    }

    /// Post `notification`, as a source would post it under the copy it holds,
    /// and let the service handle it under the core context.
    pub(crate) async fn post(&self, notification: &Value) -> Result<(), SubscriptionForwardingError> {
        let text = sonic_rs::to_vec(notification).expect("the notification writes");
        match Inbound::from_slice(&text).expect("the notification decodes") {
            Inbound::Notification(received) => Box::pin(self.service.handle_notification(&received, &ContextSpec::core_only())).await,
            Inbound::CsourceNotification(received) => Box::pin(self.service.handle_csource_notification(&received)).await,
        }
    }

    /// The notification the local subscriber was sent since the last call, as
    /// the JSON it was written as. A delivery is recorded before its POST is
    /// answered, so every notification `post` has returned for is visible here.
    pub(crate) async fn delivered(&mut self) -> Option<Value> {
        let requests = self.receiver.received_requests().await.expect("the receiver records its requests");
        let next = requests.get(self.returned)?;
        self.returned += 1;
        Some(json_text(&next.body).and_then(sonic_rs::from_str).expect("the delivered notification is JSON"))
    }

    /// How many notification slots of the local subscription were claimed.
    pub(crate) fn slots_claimed(&self) -> usize {
        self.subscriptions.claims()
    }

    /// How many deliveries were recorded as successful.
    pub(crate) fn deliveries_succeeded(&self) -> u32 {
        self.subscriptions.successes()
    }

    /// The subscriptions deleted from the store, companions included.
    pub(crate) fn deleted_subscriptions(&self) -> Vec<Identifier> {
        self.subscriptions.deleted()
    }

    /// The mappings, for a double that reads them while a request is in flight.
    pub(crate) fn maps(&self) -> Arc<ForwardingMaps> {
        Arc::clone(&self.maps)
    }

    /// The platform route, for a double that reads it while a request is in
    /// flight.
    pub(crate) fn router(&self) -> Arc<RecordingRouter> {
        Arc::clone(&self.router)
    }

    /// The registrations the tenant holds.
    pub(crate) fn registrations(&self) -> &ScriptedRegistrations {
        &self.registrations
    }

    /// The waits between the attempts at the source a registration named before,
    /// for a test to hold.
    pub(crate) fn left_copy_waits(&self) -> &HeldMoment {
        &self.left_copy_waits
    }

    /// The companion the mappings link to the local subscription.
    pub(crate) fn linked_companion(&self) -> Option<Identifier> {
        self.maps.companion()
    }

    /// Whether the store holds a subscription under `id`.
    pub(crate) fn stores(&self, id: &Identifier) -> bool {
        self.subscriptions.holds(id)
    }

    /// Store the local subscription with `members` in place of the defaults,
    /// as a committed update leaves it.
    pub(crate) fn store_local(&self, members: &Value) {
        self.subscriptions.replace(stored_subscription(members, &self.endpoint));
    }

    /// Hold the deletions of subscriptions from now on, the companion's among
    /// them, between their start and their effect.
    pub(crate) fn hold_deletions(&self) {
        self.subscriptions.hold_deletions();
    }

    /// Wait until a held deletion has started.
    pub(crate) async fn deletion_reached(&self) {
        self.subscriptions.deletion_reached().await;
    }

    /// Let the held deletion take effect.
    pub(crate) fn release_deletions(&self) {
        self.subscriptions.release_deletions();
    }

    /// The most companion updates that ran at once.
    pub(crate) fn most_updates_at_once(&self) -> usize {
        self.subscriptions.most_updates_at_once()
    }

    /// Hold `registration`, and place a reduced copy of the local subscription
    /// at its source, as a step of the subscription does at one it finds
    /// matching with no copy there.
    pub(crate) async fn place_at(&self, registration: &ContextSourceRegistration) -> Result<(), SubscriptionForwardingError> {
        self.registrations.replace(registration.clone());
        let local = local_subscription();
        let rule = self.service.standing_rule(&local).await?.expect("the companion mirrors the subscription");
        self.service.claim_placement(&local, registration, self.service.placement_lease).await?;
        self.service.bring_copy(&local, &registration.id, &rule, CopySender::Step).await.map(drop)
    }

    /// Run `change` once the next read of a subscription has returned, as a
    /// transaction that commits right after it.
    pub(crate) fn after_the_next_read(&self, change: impl FnOnce() + Send + 'static) {
        self.subscriptions.after_the_next_read(change);
    }

    /// Bring the copy at `registration` up to date by the rule the companion gave
    /// before `change` was committed.
    pub(crate) async fn bring_by_the_rule_before(&self, registration: &Identifier, change: impl FnOnce()) -> Result<(), SubscriptionForwardingError> {
        let local = local_subscription();
        let rule = self.service.standing_rule(&local).await?.expect("the companion mirrors the subscription");
        change();
        self.service.bring_copy(&local, registration, &rule, CopySender::Step).await.map(drop)
    }

    /// Delete `registration` as its deletion does: the records of the copies at
    /// its source go with it, each is owed its own deletion, and the service is
    /// told what was removed and what was owed its deletion there before.
    pub(crate) async fn remove_registration(&self, registration: &ContextSourceRegistration) -> Result<(), SubscriptionForwardingError> {
        self.maps.withdraw_copy(&local_subscription(), &registration.id).await?;
        self.registrations.remove(&registration.id);
        let removed = RemovedRegistration {
            registration: registration.clone(),
            forwarded: self.maps.last_copies_at(&registration.id),
        };
        (Arc::clone(&self.service) as Arc<dyn RegistrationRemovalHook>).removed(removed).await;
        Ok(())
    }

    /// Have the registration `before` name the source of `after` as its update
    /// does: each copy is owed its deletion at the source before and claimed anew,
    /// and the service is told what was left there.
    pub(crate) async fn move_registration(&self, before: &ContextSourceRegistration, after: ContextSourceRegistration) {
        self.move_registration_with(before, after, async {}).await;
    }

    /// Do as [`ReassemblyScene::move_registration`], the service being told once
    /// `between` ran.
    pub(crate) async fn move_registration_with(&self, before: &ContextSourceRegistration, after: ContextSourceRegistration, between: impl Future<Output = ()>) {
        let left = RemovedRegistration {
            registration: before.clone(),
            forwarded: self.maps.move_registration(&before.id),
        };
        self.registrations.replace(after);
        between.await;
        (Arc::clone(&self.service) as Arc<dyn RegistrationRemovalHook>).moved(left).await;
    }

    /// What has the registration of `after` name its source, as the transaction of
    /// its update does, before the service is told of it.
    pub(crate) fn moving_to(&self, after: ContextSourceRegistration) -> impl Fn() + Send + Sync + 'static {
        let (maps, registrations) = (Arc::clone(&self.maps), Arc::clone(&self.registrations));
        move || {
            maps.move_registration(&after.id);
            registrations.replace(after.clone());
        }
    }

    /// What removes `registration`, as the transaction of its deletion does, before the
    /// service is told of it.
    pub(crate) fn removing(&self, registration: &Identifier) -> impl Fn() + Send + Sync + 'static {
        let (maps, registrations) = (Arc::clone(&self.maps), Arc::clone(&self.registrations));
        let registration = registration.clone();
        move || {
            maps.forget(&registration);
            registrations.remove(&registration);
        }
    }

    /// Delete `copy`, which the pass read as owed its deletion some time ago.
    pub(crate) async fn delete_read_earlier(&self, copy: &ForwardedCopy) -> Result<(), SubscriptionForwardingError> {
        self.service.delete_owed(copy, CopySender::BackgroundPass).await.map(drop)
    }

    /// Run one pass while a step holds the copy at `registration`.
    pub(crate) async fn settle_overdue_beside_a_step_at(&self, registration: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let _step = self.service.copy_steps.async_lock((local_subscription(), registration.clone())).await;
        self.service.settle_overdue().await
    }

    /// Create the local subscription as the store holds it, by a request that
    /// passed through no context source.
    pub(crate) async fn create(&self) {
        self.create_through(None).await;
    }

    /// Create the local subscription as the store holds it, by a request that
    /// came with `incoming_via`: what the transaction of the creation owes is
    /// owed, and the service is told of it.
    pub(crate) async fn create_through(&self, incoming_via: Option<&Via>) {
        self.maps.record_creation(incoming_via);
        self.follow_write().await;
    }

    /// Run one pass of the background task over everything overdue.
    pub(crate) async fn settle_overdue(&self) -> Result<(), SubscriptionForwardingError> {
        self.service.settle_overdue().await
    }

    /// End every step under way, as the stop of the process or the unloading of
    /// the tenant does.
    pub(crate) async fn stop(&self) {
        self.steps.stop().await;
    }

    /// Wait until every step has ended, those nobody waited for among them.
    pub(crate) async fn steps_ended(&self) {
        self.steps.ended().await;
    }

    /// Stop the process and start it again: every step ends where it stands, and
    /// a service that knows nothing but what the store holds takes the place of the
    /// one there was.
    pub(crate) async fn restart(&mut self) {
        self.stop().await;
        self.steps = Arc::new(DetachedSteps::new(LONGER_THAN_ANY_TEST));
        let before = &self.service;
        self.service = Arc::new(
            SubscriptionForwardingService::builder()
                .live_target(ContextTarget::Live)
                .receiver(before.receiver.clone())
                .tenant(TenantRef::UnnamedDefault)
                .lookup(before.lookup.clone())
                .accounting(before.accounting.clone())
                .csource_subscriptions(before.csource_subscriptions.clone())
                .mappings(before.mappings.clone())
                .redirects(before.redirects.clone())
                .withdrawals(before.withdrawals.clone())
                .left_copy_delay(before.left_copy_delay.clone())
                .worklist(before.worklist.clone())
                .comparisons(before.comparisons.clone())
                .router(before.router.clone())
                .directory(before.directory.clone())
                .routing(before.routing.clone())
                .federation(before.federation.clone())
                .entity_query(before.entity_query.clone())
                .transport(before.transport.clone())
                .engine(offline_engine())
                .placement_lease(PLACEMENT_LEASE)
                .steps(self.steps.clone())
                .build(),
        );
    }

    /// Tell the service the expiry sweep transitioned the local subscription.
    pub(crate) async fn expire(&self) {
        (Arc::clone(&self.service) as Arc<dyn SubscriptionForwardingHook>)
            .expired(local_subscription())
            .await;
    }

    /// Update the local subscription to the state the store holds: what the
    /// transaction of the update owes is owed, and the service is told of it.
    pub(crate) async fn update(&self) {
        self.commit_update();
        self.follow_write().await;
    }

    /// Write what the transaction of an update of the local subscription does.
    pub(crate) fn commit_update(&self) {
        self.subscriptions.touch(&local_subscription());
        self.maps.owe_subscription_update();
    }

    /// Tell the service the local subscription was written, by a transaction that
    /// wrote its debts already.
    pub(crate) async fn follow_write(&self) {
        (Arc::clone(&self.service) as Arc<dyn SubscriptionForwardingHook>)
            .written(local_subscription())
            .await;
    }

    /// Delete the local subscription as its deletion does: what it leaves
    /// standing is read, its row and its companion's go with what they owe, and
    /// the service is told of it once `between` ran.
    pub(crate) async fn delete_with(&self, between: impl Future<Output = ()>) -> Result<(), SubscriptionError> {
        let hook = Arc::clone(&self.service) as Arc<dyn SubscriptionForwardingHook>;
        let teardown = hook.teardown_of(&local_subscription()).await?;
        between.await;
        self.subscriptions.remove(&local_subscription());
        if let Some(companion) = self.maps.companion() {
            self.subscriptions.remove(&companion);
        }
        self.maps.delete_local();
        hook.deleted(local_subscription(), teardown).await;
        Ok(())
    }
}
