//! Per-event memoization of notification renderings and linked-entity
//! resolutions.
//!
//! One committed change is notified to every subscription it reaches, and most
//! of them ask for the same thing: the same state of the entity, selected the
//! same way, compacted under the same context. Each distinct rendering is
//! computed once per change and shared, which is why a key names everything a
//! rendering depends on and nothing else.

use crate::{error::NotificationError, processor::payload::selection::Selection};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::query::{
    EntityQueryService,
    notification_join::{NotificationJoin, report_unresolved},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{
    graph::{LinkedGraph, RootEdges},
    holding::LinkedHolding,
    join::TraversalBounds,
    typed::TypedEntities,
};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use futures::lock::Mutex;
use iri_rs::IriBuf;
use std::{
    hash::{Hash, Hasher},
    num::NonZeroU32,
    slice::from_ref,
    sync::Arc,
};

/// The Linked Entities one notified entity reaches, as the engine traversed
/// them (clause 4.5.23), shared by every notification of one change.
pub(super) type LinkedEntities = Arc<LinkedGraph<Entity>>;

/// Which state of one change a rendering is read from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum NotifiedSource {
    /// The state the notification is about: the entity as the write left it,
    /// or as a deletion removed it.
    Notified,
    /// The state before the write.
    Previous,
}

/// The instant a state is read at.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Reading {
    /// As it stands at that instant: an instance past its `expiresAt` is no
    /// longer part of it (clause 4.22).
    StandingAt(DateTime<Utc>),
    /// As it was recorded, every instance included: what an instance held
    /// before a change is reported whatever became of it since.
    AsRecorded,
}

/// The clause 4.8 system-attribute inclusion a rendering was made with, as a
/// key member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InstantsKey(SysAttrsInclusion);

// `SysAttrsInclusion` derives no `Hash`, so the key hashes the variant it holds;
// the match names every variant, so a new one cannot hash like another.
impl Hash for InstantsKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let included = match self.0 {
            SysAttrsInclusion::Include => true,
            SysAttrsInclusion::Strip => false,
        };
        included.hash(state);
    }
}

/// Everything one compaction of a notified state depends on.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RenderingKey {
    /// The state compacted.
    source: NotifiedSource,
    /// What of it is compacted.
    selection: Selection,
    /// The subscription's `jsonldContext`, `None` for the core context.
    context: Option<IriBuf>,
    /// Whether the instances' system attributes are written.
    instants: InstantsKey,
    /// The instant the state is read at.
    reading: Reading,
}

impl RenderingKey {
    /// The key of compacting `selection` of `source` under `context`.
    pub(crate) fn new(source: NotifiedSource, selection: Selection, context: Option<&IriBuf>, sys_attrs: SysAttrsInclusion, reading: Reading) -> RenderingKey {
        RenderingKey {
            source,
            selection,
            context: context.cloned(),
            instants: InstantsKey(sys_attrs),
            reading,
        }
    }

    /// What of the state is compacted.
    pub(crate) const fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Whether the instances' system attributes are written.
    pub(crate) const fn sys_attrs(&self) -> SysAttrsInclusion {
        self.instants.0
    }

    /// The instant the state is read at.
    pub(crate) const fn reading(&self) -> Reading {
        self.reading
    }
}

/// Everything one linked-entity resolution depends on.
///
/// Clause 5.7.1.5 follows the Relationships among the "returned Attributes",
/// and what a notification returns of an entity is its subscription's
/// selection (clause 5.8.6: `notification.attributes`, `pick`, `omit` and the
/// `datasetId` instances), so the traversal is keyed on the rendering it
/// starts from rather than on the entity alone: two subscriptions selecting
/// the same instances share one traversal, and two selecting differently
/// never read each other's. Nor do one whose Entities are split and one whose are
/// whole, whose Linked Entities other holders have a part of, nor a `localOnly` one
/// and one that asks context sources.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct LinkedKey {
    /// The rendering of the notified entity whose links are followed.
    root: RenderingKey,
    /// How many levels are followed (clause 4.5.23).
    join_level: NonZeroU32,
    /// Whether the linked entities carry their system attributes.
    instants: InstantsKey,
    /// Who holds the linked entities.
    holding: LinkedHolding,
}

impl LinkedKey {
    /// The key of following the links of the rendering `root` names.
    pub(crate) const fn new(root: RenderingKey, join_level: NonZeroU32, sys_attrs: SysAttrsInclusion, holding: LinkedHolding) -> LinkedKey {
        LinkedKey {
            root,
            join_level,
            instants: InstantsKey(sys_attrs),
            holding,
        }
    }
}

/// Cache shared across every notification produced for one change event.
///
/// The entry guards are never held across an await. A rendering that is missing is
/// computed outside the map, the first insert winning and every notification then
/// reading the entry that won. A traversal can ask context sources, so the first to
/// miss one makes it and the others wait for it. Those that wait for one that fails share
/// its failure, so that a store that doesn't answer holds each of them up for one
/// deadline. It is not kept: the next notification to ask makes it anew. One that is given
/// up is made by the next that waits.
#[derive(Default)]
pub(crate) struct NotificationCompactionCache {
    /// Compacted renderings of the notified state, one per distinct key.
    renderings: DashMap<RenderingKey, Arc<Entity>>,
    /// Linked entities resolved for `join`, one traversal per rendering and
    /// join level.
    linked_entities: DashMap<LinkedKey, Arc<SharedTraversal>>,
}

/// One traversal, locked while it is made, and what it came to.
type SharedTraversal = Mutex<Option<Result<LinkedEntities, Arc<NotificationError>>>>;

impl NotificationCompactionCache {
    /// The rendering `key` names, computed by `compact` on its first request.
    ///
    /// # Errors
    ///
    /// Returns the failure of `compact`, which leaves nothing cached.
    pub(crate) async fn rendering<F, C>(&self, key: RenderingKey, compact: C) -> Result<Arc<Entity>, NotificationError>
    where
        C: FnOnce() -> F + Send,
        F: Future<Output = Result<Entity, NotificationError>> + Send,
    {
        if let Some(hit) = self.renderings.get(&key) {
            return Ok(Arc::clone(&hit));
        }
        let rendered = Arc::new(compact().await?);
        Ok(Arc::clone(&self.renderings.entry(key).or_insert(rendered)))
    }

    /// The Linked Entities `key` names, resolved by `traverse` on their first request,
    /// for which the requests of the same key meanwhile wait.
    ///
    /// # Errors
    ///
    /// Returns the failure of `traverse`, or that of the one waited for, which leaves
    /// nothing cached.
    async fn linked<F, C>(&self, key: LinkedKey, traverse: C) -> Result<LinkedEntities, Arc<NotificationError>>
    where
        C: FnOnce() -> F + Send,
        F: Future<Output = Result<LinkedGraph<Entity>, NotificationError>> + Send,
    {
        let shared = Arc::clone(&self.linked_entities.entry(key).or_default());
        let mut outcome = shared.lock().await;
        if let Some(outcome) = outcome.as_ref() {
            return outcome.clone(); // clone: every notification waiting reads the outcome
        }
        let traversed = traverse().await.map(Arc::new).map_err(Arc::new);
        *outcome = Some(traversed.clone()); // clone: the outcome is left to those waiting
        if traversed.is_err() {
            self.linked_entities.retain(|_, kept| !Arc::ptr_eq(kept, &shared));
        }
        traversed
    }
}

/// The entities `main_entity`, the rendering `key` starts from, links to,
/// resolved once per change for every notification asking for the same join
/// of the same rendering.
pub(super) async fn cached_linked_graph(
    target: &ContextTarget,
    entity_query: &EntityQueryService,
    main_entity: &Entity,
    key: LinkedKey,
    context: &ContextSpec,
    cache: &NotificationCompactionCache,
) -> Result<LinkedEntities, Arc<NotificationError>> {
    let join = NotificationJoin {
        target,
        holding: key.holding,
        join_level: key.join_level,
        sys_attrs: key.instants.0,
        context,
    };
    let bounds = TraversalBounds::of(Some(key.join_level), None);
    let traverse = || async {
        let roots = RootEdges::of::<TypedEntities>(from_ref(main_entity));
        let graph = entity_query.linked_graph(roots, &bounds, join.reading(), None).await?;
        report_unresolved(&graph.failures);
        Ok(graph)
    };
    cache.linked(key, traverse).await
}

#[cfg(test)]
mod tests {
    use crate::processor::payload::{
        cache::{LinkedKey, NotificationCompactionCache, NotifiedSource, Reading, RenderingKey},
        selected_instances::{AttributeSelection, SelectedInstances},
        selection::{EntityMembers, Selection},
    };
    use andromeda_entity::error::EntityError;
    use andromeda_linked_retrieval::{graph::LinkedGraph, holding::LinkedHolding};
    use andromeda_ngsi_ld_model::entity::Entity;
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use futures::{
        FutureExt,
        future::{join_all, pending},
        poll,
    };
    use sonic_rs::json;
    use std::{
        collections::{BTreeMap, HashSet},
        iter,
        num::NonZeroU32,
        panic::AssertUnwindSafe,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::task::yield_now;

    fn entity(id: &str) -> Entity {
        sonic_rs::from_value(&json!({"id": id, "type": "Thing"})).expect("entity")
    }

    fn key(sys_attrs: SysAttrsInclusion) -> RenderingKey {
        RenderingKey::new(NotifiedSource::Notified, Selection::Whole, None, sys_attrs, Reading::AsRecorded)
    }

    /// A rendering is computed on its first request and served from the cache
    /// to every later request of the same key; a key differing in anything
    /// the rendering depends on is computed on its own.
    #[tokio::test]
    async fn a_rendering_is_computed_once_per_key() {
        let cache = NotificationCompactionCache::default();
        let first = cache
            .rendering(key(SysAttrsInclusion::Strip), || async { Ok(entity("urn:ngsi-ld:T:1")) })
            .await
            .expect("the first rendering");
        let second = cache
            .rendering(key(SysAttrsInclusion::Strip), || async { Ok(entity("urn:ngsi-ld:T:recomputed")) })
            .await
            .expect("the cached rendering");
        assert!(Arc::ptr_eq(&first, &second), "a cached rendering is not computed again");
        pretty_assertions::assert_eq!(second.id.as_str(), "urn:ngsi-ld:T:1");
        let other = cache
            .rendering(key(SysAttrsInclusion::Include), || async { Ok(entity("urn:ngsi-ld:T:2")) })
            .await
            .expect("another rendering");
        pretty_assertions::assert_eq!(other.id.as_str(), "urn:ngsi-ld:T:2");
    }

    /// The rendering of one attribute of the notified entity, as a
    /// `notification.attributes` list selects it.
    fn listed(attribute: &str) -> RenderingKey {
        let selection = Selection::Narrowed {
            instances: SelectedInstances::from(BTreeMap::from([(attribute.parse().expect("valid attribute name"), AttributeSelection::Whole)])),
            members: EntityMembers::Unscoped,
        };
        RenderingKey::new(NotifiedSource::Notified, selection, None, SysAttrsInclusion::Strip, Reading::AsRecorded)
    }

    /// A traversal without a Linked Entity.
    fn graph() -> LinkedGraph<Entity> {
        LinkedGraph {
            roots: Vec::new(),
            nodes: iter::empty().collect(),
            held_elsewhere: HashSet::new(),
            edges: Vec::new(),
            failures: Vec::new(),
            depth: NonZeroU32::MIN,
        }
    }

    /// The key every notification below asks by.
    fn linked_key() -> LinkedKey {
        LinkedKey::new(key(SysAttrsInclusion::Strip), NonZeroU32::MIN, SysAttrsInclusion::Strip, LinkedHolding::Split)
    }

    /// Notifications that ask for the same Linked Entities at once make one traversal,
    /// which can ask context sources, and share what it comes to. With a store that lets
    /// each traversal wait for its deadline none waits for a second one. One that asks
    /// after a failure makes the traversal anew, and one that asks after that reads it.
    #[tokio::test]
    async fn a_traversal_is_made_once_for_all_that_wait_for_it_and_anew_after_a_failure() {
        let cache = NotificationCompactionCache::default();
        let made = AtomicUsize::new(0);
        let asked = || {
            cache.linked(linked_key(), || async {
                let before = made.fetch_add(1, Ordering::SeqCst);
                yield_now().await;
                if before == 0 {
                    Err(EntityError::StoreUnavailable.into())
                } else {
                    Ok(graph())
                }
            })
        };
        let failed = join_all((0..5).map(|_| asked())).await;
        assert!(failed.iter().all(Result::is_err));
        pretty_assertions::assert_eq!(made.load(Ordering::SeqCst), 1);
        let linked = join_all((0..5).map(|_| asked())).await;
        let first = linked[0].as_ref().expect("the traversal is made anew");
        assert!(linked.iter().flatten().all(|other| Arc::ptr_eq(other, first)));
        assert!(asked().await.is_ok_and(|later| Arc::ptr_eq(&later, first)));
        pretty_assertions::assert_eq!((linked.iter().flatten().count(), made.into_inner()), (5, 2));
    }

    /// A traversal can be given up with the notification that makes it, or panic. It came
    /// to nothing then, so the next one waiting makes it.
    #[tokio::test]
    async fn a_traversal_given_up_is_made_by_the_next_that_waits_for_it() {
        for panics in [false, true] {
            let cache = NotificationCompactionCache::default();
            let mut given_up = Box::pin(
                AssertUnwindSafe(cache.linked(linked_key(), || async {
                    yield_now().await;
                    assert!(!panics, "the traversal panics");
                    pending().await
                }))
                .catch_unwind(),
            );
            assert!(poll!(&mut given_up).is_pending());
            let mut waiting = Box::pin(cache.linked(linked_key(), || async { Ok(graph()) }));
            assert!(poll!(&mut waiting).is_pending(), "it waits for the traversal under way");
            pretty_assertions::assert_eq!(poll!(&mut given_up).is_ready(), panics);
            drop(given_up);
            assert!(waiting.await.is_ok(), "panics: {panics}");
        }
    }

    /// Clause 5.7.1.5 with clause 5.8.6: the Linked Entities follow the
    /// Relationships a subscription's selection returned, so two subscriptions
    /// selecting different attributes of one entity resolve apart, and two
    /// selecting the same share one resolution.
    #[test]
    fn a_linked_resolution_is_keyed_by_the_rendering_it_starts_from() {
        let one = NonZeroU32::MIN;
        let whole = LinkedHolding::Whole;
        let owner = LinkedKey::new(listed("https://example.com/owner"), one, SysAttrsInclusion::Strip, whole);
        let speed = LinkedKey::new(listed("https://example.com/speed"), one, SysAttrsInclusion::Strip, whole);
        assert_ne!(owner, speed);
        assert_eq!(owner, LinkedKey::new(listed("https://example.com/owner"), one, SysAttrsInclusion::Strip, whole));
        let deeper = NonZeroU32::new(2).expect("a positive depth");
        assert_ne!(
            owner,
            LinkedKey::new(listed("https://example.com/owner"), deeper, SysAttrsInclusion::Strip, whole)
        );
        assert_ne!(
            owner,
            LinkedKey::new(listed("https://example.com/owner"), one, SysAttrsInclusion::Include, whole)
        );
        for holding in [LinkedHolding::Split, LinkedHolding::Local] {
            assert_ne!(
                owner,
                LinkedKey::new(listed("https://example.com/owner"), one, SysAttrsInclusion::Strip, holding)
            );
        }
    }
}
