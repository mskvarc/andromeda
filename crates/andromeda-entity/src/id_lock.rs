//! Coalescing concurrent writers by entity identifier.
//!
//! Two requests that touch the same entity serialise on a broker-side mutex
//! rather than on an `entities.id` row lock. The difference matters because the
//! guards are taken *before* a pool connection is requested: a caller waiting
//! on a row lock holds a connection for the whole wait, and a burst of
//! overlapping batches would exhaust the pool waiting for itself.
//!
//! An identifier's entry counts the guards holding or waiting for its mutex,
//! and the count changes only under the entry's shard of the map. The guard
//! that takes the count to zero removes the entry under the same shard, so a
//! concurrent acquirer either finds the entry before it goes and is counted,
//! or inserts a new one after. The map therefore holds exactly the identifiers
//! held or waited for, and taking or releasing one lock touches only its own
//! shard, however many other locks are held.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use async_lock::{Mutex, MutexGuardArc};
use dashmap::DashMap;
use std::sync::Arc;

/// The mutexes serialising each entity's writes, one per identifier held or
/// waited for.
#[derive(Debug, Default)]
pub struct IdLocks {
    /// The identifiers a guard holds or waits for, each with its mutex.
    entries: DashMap<Arc<IdLockKey>, Claims>,
}

/// Identity of one mutable entity inside one context branch.
///
/// The branch is the live branch (`0`) or a Snapshot branch (its positive
/// `snapshot_key`), so the two never collide.
#[derive(Debug, PartialEq, Eq, Hash)]
struct IdLockKey {
    /// `0` for the live branch, the positive `snapshot_key` for a Snapshot branch.
    branch_key: i64,
    /// The entity whose writes the lock serialises.
    entity_id: Identifier,
}

/// One identifier's mutex and the guards holding or waiting for it.
#[derive(Debug, Default)]
struct Claims {
    /// The mutex the identifier's writes serialise on.
    lock: Arc<Mutex<()>>,
    /// How many guards hold or wait for `lock`, never zero while the entry is
    /// in the map.
    count: usize,
}

/// One identifier's lock, released when the guard drops.
#[derive(Debug)]
pub struct IdLockGuard<'a> {
    /// The held mutex. Declared first, so it is released before the claim on
    /// its entry is given up.
    _held: MutexGuardArc<()>,
    /// The guard's share of its identifier's entry.
    _claim: Claim<'a>,
}

/// A guard's share of one identifier's entry, counted from before the guard
/// waits for the mutex until it drops.
#[derive(Debug)]
struct Claim<'a> {
    /// The map the entry is in.
    locks: &'a IdLocks,
    /// The entry's key, shared with the map.
    key: Arc<IdLockKey>,
}

impl IdLocks {
    /// Lock `id` in `target`, waiting while another writer holds it.
    ///
    /// Dropping the future while it waits gives up its place, and the
    /// identifier leaves the map if nobody else holds or waits for it.
    pub async fn lock(&self, target: &ContextTarget, id: &Identifier) -> IdLockGuard<'_> {
        let (claim, lock) = self.claim(target, id);
        let held = lock.lock_arc().await;
        IdLockGuard { _held: held, _claim: claim }
    }

    /// Lock every distinct identifier of `ids` in `target`, in the order of
    /// their spellings.
    ///
    /// Two callers whose identifiers overlap take the shared ones in the same
    /// order, so neither waits on the other in a cycle. Dropping the returned
    /// guards releases every lock, and dropping the future while it waits
    /// releases the locks taken so far.
    pub async fn lock_all(&self, target: &ContextTarget, mut ids: Vec<&Identifier>) -> Vec<IdLockGuard<'_>> {
        ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        ids.dedup_by(|left, right| left.as_str() == right.as_str());
        let mut guards = Vec::with_capacity(ids.len());
        for id in ids {
            guards.push(self.lock(target, id).await);
        }
        guards
    }

    /// Count a new claim on the entry of `id` in `target`, inserting the
    /// entry if nobody holds or waits for it, and return the claim with the
    /// entry's mutex.
    fn claim(&self, target: &ContextTarget, id: &Identifier) -> (Claim<'_>, Arc<Mutex<()>>) {
        let entry = self.entries.entry(Arc::new(IdLockKey {
            branch_key: target.snapshot().map_or(0_i64, |snapshot| snapshot.key().as_i64()),
            entity_id: id.clone(), // clone: the map owns the identifier after the request ends.
        }));
        let key = Arc::clone(entry.key());
        let mut claims = entry.or_default();
        claims.count += 1;
        (Claim { locks: self, key }, Arc::clone(&claims.lock))
    }
}

impl Drop for Claim<'_> {
    // Giving up the claim must run however its guard ends, released or
    // dropped while it waited, which no derive expresses.
    fn drop(&mut self) {
        self.locks.entries.remove_if_mut(&self.key, |_, claims| {
            claims.count -= 1;
            claims.count == 0
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::id_lock::{IdLockKey, IdLocks};
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use futures::FutureExt;
    use pretty_assertions::assert_eq;
    use std::pin::pin;

    fn entity(id: &str) -> Identifier {
        id.parse().expect("valid test URI")
    }

    fn holds(locks: &IdLocks, id: &str) -> bool {
        locks.entries.contains_key(&IdLockKey {
            branch_key: 0,
            entity_id: entity(id),
        })
    }

    #[test]
    fn id_lock_reclaims_every_entry_once_its_guards_drop() {
        let locks = IdLocks::default();
        let ids = [
            entity("urn:ngsi-ld:Entity:A"),
            entity("https://example.com/entities/B"),
            entity("urn:ngsi-ld:Entity:C"),
        ];

        let guards = locks
            .lock_all(&ContextTarget::Live, ids.iter().collect())
            .now_or_never()
            .expect("nobody else holds the locks");
        assert_eq!(locks.entries.len(), 3);

        drop(guards);
        assert_eq!(locks.entries.len(), 0);
    }

    #[test]
    fn id_lock_acquire_dedupes_and_orders_ids() {
        let locks = IdLocks::default();
        let ids = [
            entity("https://example.com/entities/b"),
            entity("urn:ngsi-ld:Entity:a"),
            entity("https://example.com/entities/b"),
            entity("urn:ngsi-ld:Entity:c"),
            entity("urn:ngsi-ld:Entity:a"),
        ];
        let guards = locks
            .lock_all(&ContextTarget::Live, ids.iter().collect())
            .now_or_never()
            .expect("nobody else holds the locks");
        assert_eq!(guards.len(), 3);
        assert_eq!(locks.entries.len(), 3);
    }

    #[test]
    fn a_second_writer_of_one_entity_waits_until_the_first_releases() {
        let locks = IdLocks::default();
        let id = entity("urn:ngsi-ld:Entity:A");
        let first = locks.lock(&ContextTarget::Live, &id).now_or_never().expect("nobody else holds the lock");
        let mut second = pin!(locks.lock(&ContextTarget::Live, &id));

        assert!(
            second.as_mut().now_or_never().is_none(),
            "the second writer waits while the first holds the lock"
        );
        drop(first);

        assert!(second.now_or_never().is_some(), "the second writer takes the lock the first released");
    }

    #[test]
    fn an_entry_stays_while_a_writer_waits_and_leaves_with_the_last_guard() {
        let locks = IdLocks::default();
        let id = entity("urn:ngsi-ld:Entity:A");
        let first = locks.lock(&ContextTarget::Live, &id).now_or_never().expect("nobody else holds the lock");
        let mut second = pin!(locks.lock(&ContextTarget::Live, &id));
        assert!(second.as_mut().now_or_never().is_none());

        drop(first);
        assert!(holds(&locks, "urn:ngsi-ld:Entity:A"), "the waiting writer keeps the entry");

        let second = second.now_or_never().expect("the released lock is free");
        assert!(holds(&locks, "urn:ngsi-ld:Entity:A"));
        drop(second);
        assert_eq!(locks.entries.len(), 0);
    }

    #[test]
    fn a_writer_dropped_while_it_waits_leaves_no_entry_behind() {
        let locks = IdLocks::default();
        let id = entity("urn:ngsi-ld:Entity:A");
        let first = locks.lock(&ContextTarget::Live, &id).now_or_never().expect("nobody else holds the lock");
        let mut second = Box::pin(locks.lock(&ContextTarget::Live, &id));
        assert!(second.as_mut().now_or_never().is_none());

        drop(second);
        drop(first);

        assert_eq!(locks.entries.len(), 0);
    }

    #[test]
    fn a_chunk_takes_its_locks_in_identifier_order() {
        let locks = IdLocks::default();
        let held = entity("urn:ngsi-ld:Entity:b");
        let holder = locks.lock(&ContextTarget::Live, &held).now_or_never().expect("nobody else holds the lock");
        let ids = [entity("urn:ngsi-ld:Entity:c"), entity("urn:ngsi-ld:Entity:a"), held.clone()];
        let mut chunk = pin!(locks.lock_all(&ContextTarget::Live, ids.iter().collect()));

        assert!(chunk.as_mut().now_or_never().is_none(), "the chunk waits for the held identifier");
        assert!(holds(&locks, "urn:ngsi-ld:Entity:a"), "the identifier before the held one is taken");
        assert!(!holds(&locks, "urn:ngsi-ld:Entity:c"), "the identifier after the held one waits its turn");

        drop(holder);
        let guards = chunk.now_or_never().expect("the released lock is free");
        assert_eq!(guards.len(), 3);
    }

    #[test]
    fn a_snapshot_branch_locks_an_identifier_apart_from_the_live_branch() {
        let locks = IdLocks::default();
        let id = entity("urn:ngsi-ld:Entity:A");
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(
            SnapshotKey::try_from(3).expect("positive key"),
            "urn:ngsi-ld:Snapshot:a".parse().expect("a well-formed URI"),
        ));
        let live = locks.lock(&ContextTarget::Live, &id).now_or_never().expect("nobody else holds the lock");

        assert!(locks.lock(&snapshot, &id).now_or_never().is_some(), "the Snapshot branch's lock is free");
        drop(live);
    }
}
