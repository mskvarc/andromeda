//! A tenant's store and context sources, holding a few Sensors, Rooms and
//! Floors, for the tests that follow the hops of a filter.
//!
//! The store lists the targets of a hop by walking its own Relationships from
//! the Sensors, as the statement of the store does for a query of them, and logs
//! what it is asked for. So do the sources. Each is sent what a query of the
//! targets is narrowed to for its registration, one request for each information
//! block: the identifiers the block covers whatever their types, and the types it
//! names whatever their identifiers (clauses 4.3.6.1 and 4.3.6.3). It answers with
//! every Entity it holds that the request selects.

use crate::{
    configured_policy::{filter_complexity_limits, geometry_census_limits},
    error::EntityError,
    port::{
        linked_target::{LinkedTarget, ListedTargets, TargetListing},
        page_heads::{EntryStream, PageHead, PageHeads},
        query::{EntityQueryStore, PageRead},
        retrieved_entity::RetrievedEntity,
        retrieved_entity_reader::RetrievedEntityReader,
        split_page::{PartsRequest, SplitPage},
        split_target::{AskingPhase, SplitTarget, TargetAnswers},
        target_coverage::TargetCoverage,
    },
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
    spatial_acceleration::SpatialAcceleration,
};
use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::outcome::ForwardedEntities;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_linked_retrieval::{held::HeldIdentifiers, source::RemoteResolution};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    notification::SysAttrsSnapshot,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode, info::RegistrationInfo},
    registration_matching::{
        entity_specification::{EntitySpecification, TypeConstraint},
        registered_entities::{named_types, registered_ids},
    },
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_selection::EntitySelection,
    filter::{
        Filter,
        compiled_filter::CompiledFilter,
        language_matching::LanguageMatching,
        language_targeting::LanguageTargeting,
        listed_holders::ListedHolders,
        reading::source_held_targets::{SourceHeldTargets, TargetHolders},
    },
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
    name_stage::{Expanded, Written},
    page_window::PageWindow,
    projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
};
use andromeda_ngsi_ld_query_evaluation::{
    q::{filter_run::filter_holds, hop_steps::hop_steps},
    queried_entity::linked_entities::NoLinkedEntities,
};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_tenancy::tenant_ref::TenantRef;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sonic_rs::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, Mutex},
};

/// How many targets the store lists at once, in the order of their identifiers.
const PAGE: usize = 2;

/// The most targets the sources of a tenant are asked for unless a test says
/// otherwise.
const LIMIT: NonZeroU32 = NonZeroU32::MIN.saturating_add(2);

/// The entities a tenant stores, noting each chain it lists targets along and
/// each batch it reads.
#[derive(Default)]
pub(crate) struct Store {
    /// The entities.
    pub(crate) entities: Vec<EntityState>,
    /// Targets its Relationships name and it does not hold, beside those the
    /// Relationships of `entities` name.
    pub(crate) unheld: Vec<LinkedTarget>,
    /// The chains, by the names of their Relationships.
    pub(crate) listed: Mutex<Vec<Vec<String>>>,
    /// The batches.
    pub(crate) batches: Mutex<Vec<Vec<String>>>,
}

fn unread(method: &str) -> EntityError {
    panic!("following a hop never calls {method}")
}

impl Store {
    /// The entity `id` names, when the store holds it.
    fn held(&self, id: &Identifier) -> Option<&EntityState> {
        self.entities.iter().find(|state| state.id() == id)
    }

    /// The targets the last Relationship of `chain` names, read from the Sensors
    /// whose own state `compiled` admits, in the order of their identifiers.
    fn targets_of(&self, compiled: &CompiledEntityQuery, chain: &[&AttributeIri], passed_over: &[Option<&SourceHeldTargets>]) -> Vec<LinkedTarget> {
        let Some((last, before)) = chain.split_last() else {
            return Vec::new();
        };
        let own = compiled.selection.q.as_ref().and_then(CompiledFilter::without_hops);
        let selected = |state: &&EntityState| {
            state.id().as_str().starts_with("urn:s:") && own.as_ref().is_none_or(|own| filter_holds(own.reading(), *state, NoLinkedEntities))
        };
        let mut holders: Vec<&EntityState> = self.entities.iter().filter(selected).collect();
        for (crossed, relationship) in before.iter().enumerate() {
            let apart = passed_over.get(crossed).copied().flatten();
            let named: Vec<&str> = holders
                .iter()
                .flat_map(|state| hop_steps(*state, relationship).map(|step| step.object))
                .filter(|object| apart.is_none_or(|apart| !apart.names(object)))
                .collect();
            holders = self.entities.iter().filter(|state| named.contains(&state.id().as_str())).collect();
        }
        let mut targets: BTreeMap<String, LinkedTarget> = BTreeMap::new();
        for step in holders.iter().flat_map(|state| hop_steps(*state, last)) {
            let id: Identifier = step.object.parse().expect("an identifier");
            let held = self.held(&id);
            let target = targets.entry(step.object.to_owned()).or_insert_with(|| LinkedTarget {
                types: held.map_or_default(|state| state.types().to_vec()),
                holders: if held.is_some() {
                    TargetHolders::StoreAndSources
                } else {
                    TargetHolders::Sources
                },
                id,
            });
            for object_type in step.object_types {
                if !target.types.contains(&object_type) {
                    target.types.push(object_type);
                }
            }
        }
        targets.into_values().filter(|target| !target.types.is_empty()).collect()
    }
}

#[async_trait]
impl RetrievedEntityReader for Store {
    async fn get_batch(&self, _target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
        self.batches
            .lock()
            .expect("the log is not poisoned")
            .push(ids.iter().map(ToString::to_string).collect());
        let epoch = DateTime::<Utc>::UNIX_EPOCH;
        Ok(ids
            .iter()
            .filter_map(|id| self.held(id))
            .map(|state| {
                (
                    state.id().clone(),
                    RetrievedEntity {
                        state: Arc::new(state.clone()),
                        sys_attrs: SysAttrsSnapshot {
                            created_at: epoch,
                            modified_at: epoch,
                            expires_at: None,
                        },
                    },
                )
            })
            .collect())
    }

    async fn get_with_sys_attrs(
        &self,
        _target: &ContextTarget,
        _id: &Identifier,
        _returned: &ReturnedAttributes<'_>,
        _instance_times: InstanceSystemTimes,
    ) -> Result<Option<RetrievedEntity>, EntityError> {
        Err(unread("get_with_sys_attrs"))
    }
}

#[async_trait]
impl EntityQueryStore for Store {
    async fn query_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<PageHeads, EntityError> {
        Err(unread("query_heads"))
    }

    async fn entities_of_heads(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _heads: &[PageHead],
        _instance_times: InstanceSystemTimes,
    ) -> Result<EntryStream, EntityError> {
        Err(unread("entities_of_heads"))
    }

    async fn query_page(
        &self,
        _target: &ContextTarget,
        _compiled: &CompiledEntityQuery,
        _window: &PageWindow,
        _count: CountPolicy,
        _instance_times: InstanceSystemTimes,
    ) -> Result<PageRead, EntityError> {
        Err(unread("query_page"))
    }

    async fn query_ids(&self, _target: &ContextTarget, _compiled: &CompiledEntityQuery, _window: &PageWindow) -> Result<Vec<Identifier>, EntityError> {
        Err(unread("query_ids"))
    }

    async fn linked_targets(&self, _target: &ContextTarget, compiled: &CompiledEntityQuery, listing: &TargetListing<'_>) -> Result<ListedTargets, EntityError> {
        self.listed
            .lock()
            .expect("the log is not poisoned")
            .push(listing.chain.iter().map(ToString::to_string).collect());
        let mut left: Vec<LinkedTarget> = match listing.holders {
            ListedHolders::SourcesAlone => {
                let mut unheld = self.targets_of(compiled, listing.chain, &[]);
                unheld.retain(|target| target.holders == TargetHolders::Sources);
                unheld.extend(self.unheld.iter().cloned());
                unheld
            }
            ListedHolders::EveryHolder { passed_over, .. } => self.targets_of(compiled, listing.chain, passed_over),
        };
        let registered = |target: &LinkedTarget| match listing.holders {
            ListedHolders::SourcesAlone => false,
            ListedHolders::EveryHolder { registered, .. } => registered.unidentified([&target.id]).is_empty(),
        };
        left.retain(|target| registered(target) || target.types.iter().any(|entity_type| !listing.uncovered.contains(entity_type)));
        left.retain(|target| listing.from.is_none_or(|from| target.id.as_str() >= from.as_str()));
        let continues_from = left.get(PAGE).map(|next| next.id.as_uri().clone());
        left.truncate(PAGE);
        Ok(ListedTargets { targets: left, continues_from })
    }
}

/// A context source, and what its registration says.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    /// The mode of the registration.
    pub(crate) mode: ForwardingMode,
    /// The blocks the registration declares.
    pub(crate) blocks: Vec<RegistrationInfo>,
    /// The entities it holds.
    pub(crate) entities: Vec<EntityState>,
    /// The calls it leaves unanswered, counted from one.
    pub(crate) silent: Vec<usize>,
}

impl Source {
    /// A source holding `entities`, registered as an inclusive one for the Rooms
    /// named `urn:r:…` or `urn:f:…`.
    pub(crate) fn of_rooms(entities: Vec<EntityState>) -> Source {
        Source::of("Room", entities)
    }

    /// A source holding `entities`, registered as an inclusive one for those of
    /// `entity_type` named `urn:r:…` or `urn:f:…`.
    pub(crate) fn of(entity_type: &str, entities: Vec<EntityState>) -> Source {
        Source {
            mode: ForwardingMode::Inclusive,
            blocks: vec![block(entity_type)],
            entities,
            silent: Vec::new(),
        }
    }

    /// The source, supplementing what others hold.
    pub(crate) fn auxiliary(self) -> Source {
        Source {
            mode: ForwardingMode::Auxiliary,
            ..self
        }
    }
}

/// One request a source was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SentRequest {
    /// The place of the source among those of the tenant.
    pub(crate) source: usize,
    /// The entities it names.
    pub(crate) ids: Vec<String>,
    /// The types it names, in order.
    pub(crate) types: Vec<String>,
}

/// The context sources of a tenant, noting the targets each call asks them for.
#[derive(Debug)]
pub(crate) struct Sources {
    /// Them, in the order of the places their registrations name them by.
    pub(crate) registered: Vec<Source>,
    /// The most targets they are asked for.
    pub(crate) limit: NonZeroU32,
    /// The calls, by the identifiers they name.
    pub(crate) asked: Mutex<Vec<Vec<String>>>,
    /// The types each call names.
    pub(crate) asked_as: Mutex<Vec<Vec<String>>>,
    /// The requests the sources were sent.
    pub(crate) sent: Mutex<Vec<SentRequest>>,
}

impl Default for Sources {
    /// One source of Rooms, holding none.
    fn default() -> Sources {
        Sources::from(vec![Source::of_rooms(Vec::new())])
    }
}

impl From<Vec<Source>> for Sources {
    /// `sources`, asked for a few targets at most.
    fn from(sources: Vec<Source>) -> Sources {
        Sources {
            registered: sources,
            limit: LIMIT,
            asked: Mutex::default(),
            asked_as: Mutex::default(),
            sent: Mutex::default(),
        }
    }
}

impl Sources {
    /// The registration of the source at `place`.
    fn registration(&self, place: usize) -> ContextSourceRegistration {
        let source = &self.registered[place];
        let document = json!({
            "id": format!("urn:csr:{place}"),
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "mode": match source.mode {
                ForwardingMode::Inclusive => "inclusive",
                ForwardingMode::Exclusive => "exclusive",
                ForwardingMode::Redirect => "redirect",
                ForwardingMode::Auxiliary => "auxiliary",
            },
            "information": [{"entities": [{"type": "Any"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        });
        let mut registration: ContextSourceRegistration = sonic_rs::from_value(&document).expect("a registration");
        registration.coverage.information = source.blocks.clone();
        registration
    }

    /// The registrations asked in `phase` that match an entity of one of `types`.
    fn matching(&self, types: &[EntityTypeName], phase: AskingPhase) -> Vec<ContextSourceRegistration> {
        let of_the_types = EntitySpecification {
            types: TypeConstraint::OneOf(types),
            ids: &[],
            id_pattern: None,
        };
        (0..self.registered.len())
            .filter(|place| match self.registered[*place].mode {
                ForwardingMode::Inclusive | ForwardingMode::Exclusive | ForwardingMode::Redirect => phase == AskingPhase::Holders,
                ForwardingMode::Auxiliary => phase == AskingPhase::Supplements,
            })
            .map(|place| self.registration(place))
            .filter(|registration| registration.coverage.information.iter().any(|block| of_the_types.matches_entity_axis(block)))
            .collect()
    }

    /// Note a call for `targets`, each with the types it is asked for by.
    fn note<'t>(&self, targets: impl Iterator<Item = (&'t Identifier, &'t [EntityTypeName])> + Clone) {
        let mut asked = self.asked.lock().expect("the log is not poisoned");
        asked.push(targets.clone().map(|(id, _)| id.to_string()).collect());
        let mut asked_as = self.asked_as.lock().expect("the log is not poisoned");
        asked_as.push(targets.flat_map(|(_, types)| types).map(ToString::to_string).collect());
    }

    /// Send the sources of `registrations` the query naming `ids`, of any of
    /// `types`, and answer what they do and which leave it unanswered.
    fn send(&self, registrations: &[ContextSourceRegistration], ids: &[&Identifier], types: &[&EntityTypeName]) -> TargetAnswers {
        let call = self.asked.lock().expect("the log is not poisoned").len();
        let mut answered = TargetAnswers::default();
        for registration in registrations {
            let place: usize = registration
                .id
                .as_str()
                .rsplit(':')
                .next()
                .and_then(|place| place.parse().ok())
                .expect("a place");
            let source = &self.registered[place];
            let mut requests: Vec<(SentRequest, Vec<String>, Vec<RegistrationInfo>)> = Vec::new();
            for block in &registration.coverage.information {
                let mut request = SentRequest {
                    source: place,
                    ids: registered_ids(block, ids.iter().copied()).map(ToString::to_string).collect(),
                    types: named_types(block, types.iter().copied()).map(ToString::to_string).collect(),
                };
                request.types.sort_unstable();
                request.types.dedup();
                if request.ids.is_empty() || request.types.is_empty() {
                    continue;
                }
                let attributes: Vec<String> = block.attribute_names().map(ToString::to_string).collect();
                match requests.iter_mut().find(|(known, asked, _)| *known == request && *asked == attributes) {
                    Some((_, _, blocks)) => blocks.push(block.clone()),
                    None => requests.push((request, attributes, vec![block.clone()])),
                }
            }
            for (request, attributes, blocks) in requests {
                if source.silent.contains(&call) {
                    answered
                        .failures
                        .extend(ids.first().map(|first| LinkedResolutionFailure::unreachable(first, &"no response")));
                } else {
                    answered.answers.push(ForwardedEntities {
                        registration_id: Some(registration.id.clone()),
                        mode: source.mode,
                        information: blocks.into(),
                        entities: source
                            .entities
                            .iter()
                            .filter_map(|held| selected(held, &request, &attributes))
                            .map(received)
                            .collect(),
                        warnings: Vec::new(),
                        linked_map: None,
                    });
                }
                self.sent.lock().expect("the log is not poisoned").push(request);
            }
        }
        answered
    }

    /// Send what `request` asks of the sources, and answer the parts of its targets.
    fn parts(&self, mut request: PartsRequest<'_>) -> TargetAnswers {
        let ids: Vec<&Identifier> = request.targets().iter().map(|target| &target.id).collect();
        let types: Vec<&EntityTypeName> = request.targets().iter().flat_map(|target| &target.types).collect();
        let registrations = request.take_registrations();
        let TargetAnswers { answers, failures } = self.send(&registrations, &ids, &types);
        TargetAnswers {
            answers: request.parts_of(answers),
            failures,
        }
    }
}

/// `held` as a source answers `request` with it, narrowed to `attributes` where
/// any are named, `None` when the request does not select it or it has none of
/// them (clause 5.7.2.4).
fn selected(held: &EntityState, request: &SentRequest, attributes: &[String]) -> Option<EntityState> {
    let of_a_type = held.types().iter().any(|held| request.types.iter().any(|asked| asked == held.as_str()));
    if !of_a_type || !request.ids.iter().any(|id| id == held.id().as_str()) {
        return None;
    }
    let mut held = held.clone();
    if !attributes.is_empty() {
        held.attributes_mut().retain(|name, _| attributes.iter().any(|asked| asked == name.as_str()));
        if held.attributes().is_empty() {
            return None;
        }
    }
    Some(held)
}

/// The block of a registration for the entities of `entity_type` named
/// `urn:r:…` or `urn:f:…`.
pub(crate) fn block(entity_type: &str) -> RegistrationInfo {
    sonic_rs::from_value(&json!({"entities": [{"type": format!("https://example.com/{entity_type}"), "idPattern": "^urn:[rf]:"}]}))
        .expect("a registration block")
}

/// The block of a registration for the `attributes` of the entities of
/// `entity_type`.
pub(crate) fn block_of_attributes(entity_type: &str, attributes: &[&str]) -> RegistrationInfo {
    let full = |name: &str| format!("https://example.com/{name}");
    let names: Vec<String> = attributes.iter().map(|name| full(name)).collect();
    sonic_rs::from_value(&json!({"entities": [{"type": full(entity_type)}], "propertyNames": names})).expect("a registration block")
}

/// `state` as a source answers with it.
pub(crate) fn received(state: EntityState) -> ReceivedState {
    ReceivedState {
        state,
        system_times: EntitySystemTimes::default(),
        linked: Vec::new(),
    }
}

#[async_trait]
impl RemoteLinkedEntitySource for Sources {
    async fn fetch_linked(
        &self,
        _id: &Identifier,
        _remaining_depth: NonZeroU32,
        _held: HeldIdentifiers<'_>,
        _context: &ContextSpec,
    ) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        Err(unread("fetch_linked"))
    }

    fn concurrency(&self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }

    fn reaches_sources(&self) -> bool {
        !self.registered.is_empty()
    }

    fn target_limit(&self) -> NonZeroU32 {
        self.limit
    }

    async fn coverage(&self, types: &[EntityTypeName]) -> Result<TargetCoverage, EntityError> {
        let blocks = |phase: AskingPhase| {
            let matching = self.matching(types, phase).into_iter();
            matching.flat_map(|registration| registration.coverage.information).collect()
        };
        Ok(TargetCoverage {
            holding: blocks(AskingPhase::Holders),
            supplementing: blocks(AskingPhase::Supplements),
        })
    }

    async fn fetch_targets(&self, targets: &[LinkedTarget]) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        self.note(targets.iter().map(|target| (&target.id, target.types.as_slice())));
        let ids: Vec<&Identifier> = targets.iter().map(|target| &target.id).collect();
        let types: Vec<EntityTypeName> = targets.iter().flat_map(|target| &target.types).cloned().collect();
        let TargetAnswers { answers, failures } = self.send(&self.matching(&types, AskingPhase::Holders), &ids, &types.iter().collect::<Vec<_>>());
        Ok(RemoteResolution {
            entities: EntityQueryService::merge_with_forwarded(Vec::new(), answers),
            failures,
        })
    }

    async fn fetch_parts(&self, targets: &[SplitTarget]) -> Result<TargetAnswers, EntityError> {
        self.note(targets.iter().map(|target| (&target.id, target.types.as_slice())));
        let types: Vec<EntityTypeName> = targets.iter().flat_map(|target| &target.types).cloned().collect();
        let page = SplitPage::new(targets);
        let mut answered = self.parts(page.asked_of_holders(self.matching(&types, AskingPhase::Holders)));
        let supplements = self.parts(page.asked_of_supplements(self.matching(&types, AskingPhase::Supplements), &answered.answers));
        answered.answers.extend(supplements.answers);
        answered.failures.extend(supplements.failures);
        Ok(answered)
    }
}

/// A tenant's store and context sources, and the service over both.
pub(crate) struct Tenant {
    /// The store.
    pub(crate) store: Arc<Store>,
    /// The sources.
    sources: Arc<Sources>,
    /// The service.
    pub(crate) service: EntityQueryService,
}

impl Tenant {
    /// The tenant of `store` and `sources`.
    pub(crate) fn of(store: Store, sources: Sources) -> Tenant {
        let store = Arc::new(store);
        let sources = Arc::new(sources);
        let service = EntityQueryService::builder()
            .retrieved_entities(Arc::clone(&store) as Arc<dyn RetrievedEntityReader>)
            .query_store(Arc::clone(&store) as Arc<dyn EntityQueryStore>)
            .engine(JsonLdEngine::builder().allow_remote(false).build().expect("build engine"))
            .spatial(SpatialAcceleration::StoreVerified)
            .tenant(TenantRef::UnnamedDefault)
            .remote_linked(Some(Arc::clone(&sources) as Arc<dyn RemoteLinkedEntitySource>))
            .geo_admission(GeoQueryAdmission::new(
                geometry_census_limits(&RequestLimitsConfig::default()),
                NearDistanceBand::Refused,
            ))
            .language_targeting(LanguageTargeting::Specification)
            .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
            .build();
        Tenant { store, sources, service }
    }

    /// The chains the store listed targets of.
    pub(crate) fn listed(&self) -> Vec<Vec<String>> {
        self.store.listed.lock().expect("the log is not poisoned").clone()
    }

    /// The batches the store read.
    pub(crate) fn batches(&self) -> Vec<Vec<String>> {
        self.store.batches.lock().expect("the log is not poisoned").clone()
    }

    /// The targets each call asked the sources for.
    pub(crate) fn asked(&self) -> Vec<Vec<String>> {
        self.sources.asked.lock().expect("the log is not poisoned").clone()
    }

    /// The requests the sources were sent.
    pub(crate) fn sent(&self) -> Vec<SentRequest> {
        self.sources.sent.lock().expect("the log is not poisoned").clone()
    }

    /// The types each call asked the sources for targets by.
    pub(crate) fn asked_as(&self) -> Vec<Vec<String>> {
        self.sources.asked_as.lock().expect("the log is not poisoned").clone()
    }
}

/// The filter `q` writes over absolute names.
pub(crate) fn expanded(q: &str) -> Filter<Expanded> {
    q.parse::<Filter<Written>>()
        .expect("the filter parses")
        .into_expanded()
        .expect("absolute names")
}

/// The query filtering every entity by `q`.
pub(crate) fn compiled(q: &str) -> CompiledEntityQuery {
    let q = CompiledFilter::new(expanded(q), LanguageMatching::TagEquality);
    CompiledEntityQuery::builder().selection(EntitySelection::builder().q(Some(q)).build()).build()
}

/// The state the expanded `document` is.
pub(crate) fn state(document: &Value) -> EntityState {
    EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored state")
}

/// A Sensor `id` whose `room` names `room`, declared of `object_type` when one
/// is given.
pub(crate) fn sensor(id: &str, room: &str, object_type: Option<&str>) -> EntityState {
    let mut relationship = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
        "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": room}]
    });
    if let Some(object_type) = object_type {
        relationship["https://uri.etsi.org/ngsi-ld/hasObjectType"] = json!([{"@id": object_type}]);
    }
    state(&json!([{"@id": id, "@type": ["https://example.com/Sensor"], "https://example.com/room": [relationship]}]))
}
