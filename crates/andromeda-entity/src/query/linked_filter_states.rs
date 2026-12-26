//! Gathering the entity states the `rel{…}` hops of an in-memory filter cross
//! into (clause 4.9).
//!
//! A filter matched in memory, a subscription's `q`, a deferred split-query
//! filter, reads the linked entities of its hops from a [`LinkedStates`]
//! filled beforehand. A hop "makes a sub-query on matching target objects"
//! (clause 4.9 EXAMPLE 13), so what has to be read follows from the filter and
//! the entities it is matched against: the objects of each hop's Relationship,
//! then, for a chained hop, the objects the next Relationship names in those
//! entities, and so on. Each level is one batch read of the store.
//!
//! A query over whole Entities also reaches the objects the store does not hold
//! whose Relationship carries an `objectType` (clause 4.5.23.1), each level one
//! paged query of the context sources. A subscription is decided while the
//! notifications of others wait, and a source may take its whole timeout to
//! answer, so its hops end at the store.

use crate::{
    error::EntityError,
    port::linked_target::LinkedTarget,
    query::{
        EntityQueryService,
        asked_targets::AskedTargets,
        pending_step::{PendingStep, chains_of, first_steps, named_targets},
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_linked_retrieval::source::RemoteResolution;
use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use andromeda_ngsi_ld_query::{filter::Filter, name_stage::Expanded};
use andromeda_ngsi_ld_query_evaluation::queried_entity::attribute_reading::QueriedEntity;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use chrono::{DateTime, Utc};
use std::{borrow::Cow, sync::Arc};

/// The entities the hops of a filter reach.
#[derive(Debug, Default)]
pub struct GatheredStates {
    /// The state of each.
    pub linked: LinkedStates,
    /// What the context sources left unanswered: the hops reach nothing
    /// through it.
    pub failures: Vec<LinkedResolutionFailure>,
}

/// Where a gathering reads the entities its hops name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HopReach {
    /// The store alone.
    Store,
    /// The store, and the context sources for what it does not hold.
    ContextSources,
}

impl EntityQueryService {
    /// Read from the store every entity the hops of `filters` reach from
    /// `roots`, each as it stands at `at`.
    ///
    /// A linked entity is read as it currently stands, its instances past their
    /// `expiresAt` left out (clause 4.22), which is how the store's own
    /// compilation of a hop lands on it. An object the store holds no entity for
    /// reaches nothing. Each level continues only along the path left after a
    /// hop, so the levels end with the deepest hop chain of the filters, a cycle
    /// of Relationships included.
    ///
    /// The first level is read off `roots` before anything is awaited, so the
    /// roots need not outlive the call nor be shared across threads.
    ///
    /// # Errors
    ///
    /// Returns the store's [`EntityError`] when a level cannot be read.
    pub fn linked_filter_states<'s, 'a, E: QueriedEntity<'a>>(
        &'s self,
        target: &'s ContextTarget,
        roots: &[E],
        filters: &[&Filter<Expanded>],
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<LinkedStates, EntityError>> + Send + 's {
        let chains = filters.iter().flat_map(|filter| chains_of(filter)).collect();
        let gathering = self.gather_from(target, roots, chains, HopReach::Store, at);
        async move { gathering.await.map(|gathered| gathered.linked) }
    }

    /// Read every entity the Relationships of `chains`, each outermost first,
    /// reach from `roots`, as [`EntityQueryService::linked_filter_states`] reads
    /// those of a filter, and from the context sources those the store does not
    /// hold.
    ///
    /// # Errors
    ///
    /// Returns the store's [`EntityError`] when a level cannot be read, and
    /// [`EntityError::LinkedTargets`] when the levels reach more entities of
    /// context sources than one request gathers.
    pub(crate) fn distributed_linked_states<'s, 'a, E: QueriedEntity<'a>>(
        &'s self,
        target: &'s ContextTarget,
        roots: &[E],
        chains: Vec<Vec<AttributeIri>>,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<GatheredStates, EntityError>> + Send + 's {
        self.gather_from(target, roots, chains, HopReach::ContextSources, at)
    }

    /// Read every entity the Relationships of `chains` reach from `roots`, as
    /// far as `reach` goes.
    fn gather_from<'s, 'a, E: QueriedEntity<'a>>(
        &'s self,
        target: &'s ContextTarget,
        roots: &[E],
        chains: Vec<Vec<AttributeIri>>,
        reach: HopReach,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<GatheredStates, EntityError>> + Send + 's {
        let pending = first_steps(roots, &chains);
        self.gather_linked(target, chains, pending, reach, at)
    }

    /// Read the entities `pending` names, then every entity the hops continue
    /// into from them, level by level.
    async fn gather_linked(
        &self,
        target: &ContextTarget,
        chains: Vec<Vec<AttributeIri>>,
        mut pending: Vec<PendingStep>,
        reach: HopReach,
        at: DateTime<Utc>,
    ) -> Result<GatheredStates, EntityError> {
        let asks_sources = reach == HopReach::ContextSources && self.consults_sources(target);
        let mut gathered = GatheredStates::default();
        let mut asked = AskedTargets::default();
        while !pending.is_empty() {
            let linked = &gathered.linked;
            let unread = unread_among(pending.iter().map(PendingStep::id), linked);
            if !unread.is_empty() {
                // Clause 4.22: an Entity past its `expiresAt` is invalid, so no
                // hop lands on it.
                for (_, retrieved) in self.retrieved_entities.get_batch(target, &unread).await? {
                    if !retrieved.state.expired_at(at) {
                        gathered.linked.insert(standing(retrieved.state, at));
                    }
                }
            }
            if asks_sources {
                let unheld = pending.iter().filter(|step| !gathered.linked.holds(step.id())).map(PendingStep::target);
                let unheld = named_targets(unheld, |_| None);
                let covered = self.covered_targets(unheld).await?;
                let resolved = self.fetch_targets(&asked.admit(covered), asked.len()).await?;
                for received in resolved.entities {
                    if !received.state.expired_at(at) {
                        gathered.linked.insert_from_source(standing(Arc::new(received.state), at));
                    }
                }
                gathered.failures.extend(resolved.failures);
            }
            let linked = &gathered.linked;
            pending = pending.iter().flat_map(|step| step.beyond(&chains, linked)).collect();
        }
        Ok(gathered)
    }

    /// Whether a target the store does not hold in the branch `target` is asked
    /// of context sources: a Snapshot holds what it captured, and a tenant
    /// without a registration has none to ask.
    pub(crate) fn consults_sources(&self, target: &ContextTarget) -> bool {
        target.permits_federation() && self.remote_linked.as_ref().is_some_and(|remote| remote.reaches_sources())
    }

    /// Fetch `targets` from the context sources, `asked` being how many the
    /// request has asked them for with these.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::LinkedTargets`] when `asked` passes the most one
    /// request gathers or the sources answer more, and the store's failure when
    /// the registrations cannot be read.
    pub(crate) async fn fetch_targets(&self, targets: &[LinkedTarget], asked: usize) -> Result<RemoteResolution<ReceivedState>, EntityError> {
        let Some(remote) = self.remote_linked.as_ref().filter(|_| !targets.is_empty()) else {
            return Ok(RemoteResolution {
                entities: Vec::new(),
                failures: Vec::new(),
            });
        };
        self.target_limit().admit(asked)?;
        remote.fetch_targets(targets).await
    }
}

/// Those of `ids` that `linked` does not hold, each once in the order of their
/// text, as one batch reads them.
pub(crate) fn unread_among<'i>(ids: impl Iterator<Item = &'i Identifier>, linked: &LinkedStates) -> Vec<Identifier> {
    let mut unread: Vec<Identifier> = ids.filter(|id| !linked.holds(id)).cloned().collect(); // clone: the batch read takes the identifiers the caller keeps
    unread.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    unread.dedup();
    unread
}

/// The state as it stands at `at`, shared unchanged when no instance of it has
/// expired.
pub(crate) fn standing(state: Arc<EntityState>, at: DateTime<Utc>) -> Arc<EntityState> {
    let expired_removed = match state.standing_at(at) {
        Cow::Owned(standing) => Some(standing),
        Cow::Borrowed(_) => None,
    };
    expired_removed.map_or(state, Arc::new)
}

#[cfg(test)]
mod tests {
    use crate::{
        configured_policy::{filter_complexity_limits, geometry_census_limits},
        error::EntityError,
        port::{
            linked_target::{ListedTargets, TargetListing},
            page_heads::{EntryStream, PageHead, PageHeads},
            query::{EntityQueryStore, PageOutcome, PageRead},
            retrieved_entity::RetrievedEntity,
            retrieved_entity_reader::RetrievedEntityReader,
        },
        query::EntityQueryService,
        spatial_acceleration::SpatialAcceleration,
    };
    use andromeda_configuration::schema::request_limits::RequestLimitsConfig;
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_jsonld::engine::processor::JsonLdEngine;
    use andromeda_ngsi_ld_entity::{entity_state::EntityState, queried::linked_states::LinkedStates};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        entity::compiled::CompiledEntityQuery,
        filter::{Filter, language_targeting::LanguageTargeting},
        geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
        name_stage::Written,
        page_window::PageWindow,
        projection::{instance_system_times::InstanceSystemTimes, returned_attributes::ReturnedAttributes},
    };
    use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::TargetDeclaration;
    use andromeda_tenancy::tenant_ref::TenantRef;
    use async_trait::async_trait;
    use chrono::{DateTime, TimeZone, Utc};
    use sonic_rs::{Value, json};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";
    const RELATIONSHIP: &str = "https://uri.etsi.org/ngsi-ld/Relationship";

    /// A store holding a few entities, recording the batches it was asked for.
    struct Held {
        entities: HashMap<Identifier, Arc<EntityState>>,
        batches: Mutex<Vec<Vec<String>>>,
    }

    fn unread(method: &str) -> EntityError {
        panic!("the linked-state gathering reads through get_batch alone, not {method}")
    }

    #[async_trait]
    impl RetrievedEntityReader for Held {
        async fn get_batch(&self, _target: &ContextTarget, ids: &[Identifier]) -> Result<HashMap<Identifier, RetrievedEntity>, EntityError> {
            self.batches
                .lock()
                .expect("the batch log is not poisoned")
                .push(ids.iter().map(|id| id.as_str().to_owned()).collect());
            Ok(ids
                .iter()
                .filter_map(|id| {
                    let state = self.entities.get(id)?;
                    Some((
                        id.clone(),
                        RetrievedEntity {
                            state: Arc::clone(state),
                            sys_attrs: SysAttrsSnapshot {
                                created_at: instant(2024),
                                modified_at: instant(2024),
                                expires_at: None,
                            },
                        },
                    ))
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
    impl EntityQueryStore for Held {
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
            Err(unread("query_ids"))
        }

        async fn linked_targets(
            &self,
            _target: &ContextTarget,
            _compiled: &CompiledEntityQuery,
            _listing: &TargetListing<'_>,
        ) -> Result<ListedTargets, EntityError> {
            Err(unread("linked_targets"))
        }
    }

    fn instant(year: i32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, 1, 1, 0, 0, 0).single().expect("a valid instant")
    }

    fn state(document: &Value) -> Arc<EntityState> {
        Arc::new(EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored entity decodes"))
    }

    /// An entity of type T whose `next` Relationship names `next` and whose
    /// `zone` is `zone`, valid until `zone_expires`.
    fn node(id: &str, next: Option<&str>, zone: &str, zone_expires: Option<&str>) -> Arc<EntityState> {
        let mut document = json!([{
            "@id": id,
            "@type": ["https://example.com/T"],
            "https://example.com/zone": [{"@type": [PROPERTY], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": zone}]}]
        }]);
        if let Some(expires) = zone_expires {
            document[0]["https://example.com/zone"][0]["https://uri.etsi.org/ngsi-ld/expiresAt"] =
                json!([{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": expires}]);
        }
        if let Some(next) = next {
            document[0]["https://example.com/next"] = json!([{"@type": [RELATIONSHIP], "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": next}]}]);
        }
        state(&document)
    }

    fn service(held: &Arc<Held>) -> EntityQueryService {
        EntityQueryService::builder()
            .retrieved_entities(Arc::clone(held) as Arc<dyn RetrievedEntityReader>)
            .query_store(Arc::clone(held) as Arc<dyn EntityQueryStore>)
            .engine(JsonLdEngine::builder().allow_remote(false).build().expect("build engine"))
            .spatial(SpatialAcceleration::StoreVerified)
            .tenant(TenantRef::UnnamedDefault)
            .remote_linked(None)
            .geo_admission(GeoQueryAdmission::new(
                geometry_census_limits(&RequestLimitsConfig::default()),
                NearDistanceBand::Refused,
            ))
            .language_targeting(LanguageTargeting::Specification)
            .filter_complexity(filter_complexity_limits(&RequestLimitsConfig::default()))
            .build()
    }

    /// The store holding `a -> b -> c -> a`, the root `r -> a`, each with its
    /// zone.
    fn cycle() -> Arc<Held> {
        let entities = [
            node("urn:a", Some("urn:b"), "north", None),
            node("urn:b", Some("urn:c"), "south", None),
            node("urn:c", Some("urn:a"), "east", Some("2020-01-01T00:00:00Z")),
        ];
        Arc::new(Held {
            entities: entities.into_iter().map(|state| (state.id().clone(), state)).collect(),
            batches: Mutex::new(Vec::new()),
        })
    }

    async fn gather(held: &Arc<Held>, q: &str) -> LinkedStates {
        let root = node("urn:r", Some("urn:a"), "west", None);
        let filter = q
            .parse::<Filter<Written>>()
            .expect("the filter parses")
            .into_expanded()
            .expect("absolute names");
        service(held)
            .linked_filter_states(&ContextTarget::Live, &[root.as_ref()], &[&filter], instant(2025))
            .await
            .expect("the store answers")
    }

    fn held_ids(linked: &LinkedStates) -> Vec<&str> {
        let mut ids: Vec<&str> = ["urn:a", "urn:b", "urn:c"]
            .into_iter()
            .filter(|id| linked.holds(&id.parse().expect("valid URI")))
            .collect();
        ids.sort_unstable();
        ids
    }

    #[tokio::test]
    async fn the_entities_a_hop_reaches_are_gathered() {
        let held = cycle();
        let linked = gather(&held, "\"https://example.com/next\"{\"https://example.com/zone\"}==\"north\"").await;
        pretty_assertions::assert_eq!(held_ids(&linked), vec!["urn:a"]);
        pretty_assertions::assert_eq!(*held.batches.lock().expect("not poisoned"), vec![vec!["urn:a".to_owned()]]);
    }

    #[tokio::test]
    async fn a_second_hop_is_gathered_from_the_first_level() {
        let held = cycle();
        let linked = gather(
            &held,
            "\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/zone\"}}==\"south\"",
        )
        .await;
        pretty_assertions::assert_eq!(held_ids(&linked), vec!["urn:a", "urn:b"]);
        pretty_assertions::assert_eq!(held.batches.lock().expect("not poisoned").len(), 2, "one batch per level");
    }

    /// `a -> b -> c -> a` is a cycle, yet the gathering ends with the deepest
    /// hop chain the filter writes, and an entity already read is not read
    /// again.
    #[tokio::test]
    async fn a_relationship_cycle_stops_at_the_deepest_hop() {
        let held = cycle();
        let four_hops = "\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/zone\"}}}}";
        let linked = gather(&held, four_hops).await;
        pretty_assertions::assert_eq!(held_ids(&linked), vec!["urn:a", "urn:b", "urn:c"]);
        pretty_assertions::assert_eq!(held.batches.lock().expect("not poisoned").len(), 3, "the fourth level is already held");
    }

    /// Clause 4.22: an instance past its `expiresAt` is invalid, so the linked
    /// state carries it no longer.
    #[tokio::test]
    async fn an_expired_instance_of_a_linked_entity_is_not_read() {
        let held = cycle();
        let three_hops = "\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/next\"{\"https://example.com/zone\"}}}";
        let linked = gather(&held, three_hops).await;
        let c = linked
            .reached(&"urn:c".parse().expect("valid URI"), TargetDeclaration::Undeclared)
            .expect("c is gathered");
        assert!(c.attributes().get("https://example.com/zone").is_none(), "the expired zone is left out");
    }
}
