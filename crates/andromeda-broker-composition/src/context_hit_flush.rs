//! Durable flushing of one tenant's JSON-LD context hit counter.
//!
//! A supervised scheduled task moves the accumulated hits into the store every
//! flush interval while the tenant is loaded. The tenant's teardown drains what
//! is left once nothing can count a hit any more, before the tenant's pool
//! closes.
//!
//! The store writes through the tenant's one background connection, which
//! other background work may hold for long. A flush waits for its writer
//! before it holds the readers of the counts off, so a request reading
//! `numberOfHits` waits for the write's statement at most, never for that
//! connection.

use andromeda_context_registry::{
    error::ContextRegistryError,
    hit_store::{ContextHitStore, ContextHitWriter},
};
use andromeda_jsonld::hit_counter::HitCounter;
use std::{sync::Arc, time::Duration};
use tokio::time::sleep;

/// How many times the final drain may fail before the tenant stops waiting.
///
/// Shutdown has to finish. An unreachable database would otherwise hold the
/// awaited teardown open forever, and clause 5.13.3.5 makes `numberOfHits`
/// optional, so losing a bounded number of access counts is a smaller failure
/// than a broker that never exits.
const FINAL_FLUSH_ATTEMPTS: u32 = 3;

/// One tenant's hit counter and the store its hits are flushed to.
pub(crate) struct ContextHitFlush {
    /// The hits counted since the last flush that landed.
    counter: Arc<HitCounter>,
    /// Where the hits are added to each stored `@context`'s count.
    store: Arc<dyn ContextHitStore>,
    /// How often the hits are flushed, and how long a failed final drain waits
    /// before it tries again.
    interval: Duration,
}

impl ContextHitFlush {
    /// Flush the hits `counter` accumulates into `store` every `interval`.
    pub(crate) fn new(counter: Arc<HitCounter>, store: Arc<dyn ContextHitStore>, interval: Duration) -> ContextHitFlush {
        ContextHitFlush { counter, store, interval }
    }

    /// How often the hits are flushed.
    pub(crate) const fn interval(&self) -> Duration {
        self.interval
    }

    /// Move the accumulated hits into the store, restoring every one of them to
    /// the counter when the store refuses, so concurrent increments stay
    /// additive. A counter holding no hit opens no writer.
    ///
    /// # Errors
    ///
    /// Returns the store's [`ContextRegistryError`] when it hands out no
    /// writer or refuses the hits.
    pub(crate) async fn flush(&self) -> Result<(), ContextRegistryError> {
        if self.counter.is_empty() {
            return Ok(());
        }
        let flushed = match self.store.hit_writer().await {
            Ok(mut writer) => self.write(writer.as_mut()).await,
            Err(error) => Err(error),
        };
        if let Err(error) = &flushed {
            tracing::warn!(error = %error, event = "context_hit_flush_failed");
        }
        flushed
    }

    /// Drain the counter into `writer`, holding readers off from the drain
    /// until the store has taken the deltas or they are back in the counter.
    ///
    /// # Errors
    ///
    /// Returns the store's [`ContextRegistryError`] when it refuses the hits,
    /// which are then back in the counter.
    async fn write(&self, writer: &mut dyn ContextHitWriter) -> Result<(), ContextRegistryError> {
        let _readers_held_off = self.counter.flush_exclusively().await;
        let pending = self.counter.drain();
        if pending.is_empty() {
            return Ok(());
        }
        let refused = writer.flush_hits(&pending).await;
        if refused.is_err() {
            self.counter.requeue(pending);
        }
        refused
    }

    /// Drain the counter on the way out, giving up after
    /// [`FINAL_FLUSH_ATTEMPTS`] consecutive failures.
    ///
    /// A successful pass does not restore the budget: a store that keeps
    /// accepting writes empties the counter, and one that does not must not be
    /// retried indefinitely just because an earlier pass landed.
    pub(crate) async fn drain(&self) {
        let mut failures = 0_u32;
        while failures < FINAL_FLUSH_ATTEMPTS {
            if self.counter.is_empty() {
                tracing::info!(event = "context_hit_final_flush_complete");
                return;
            }
            let written = match self.store.hit_writer().await {
                Ok(mut writer) => self.write(writer.as_mut()).await,
                Err(error) => Err(error),
            };
            if let Err(error) = written {
                failures += 1;
                tracing::warn!(error = %error, attempt = failures, limit = FINAL_FLUSH_ATTEMPTS, event = "context_hit_final_flush_failed");
                if failures < FINAL_FLUSH_ATTEMPTS {
                    sleep(self.interval).await;
                }
            }
        }
        tracing::error!(
            limit = FINAL_FLUSH_ATTEMPTS,
            event = "context_hit_final_flush_abandoned",
            "shutdown continues without the remaining clause 5.13.3.5 access counts"
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::context_hit_flush::{ContextHitFlush, FINAL_FLUSH_ATTEMPTS};
    use andromeda_context_registry::{
        error::ContextRegistryError,
        hit_store::{ContextHitStore, ContextHitStoreFuture, ContextHitWriter, ContextHitWriterFuture},
    };
    use andromeda_jsonld::hit_counter::{HitCounter, HitDelta};
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use futures::{FutureExt, poll};
    use iri_rs::IriBuf;
    use std::{
        sync::{
            Arc,
            Mutex,
            atomic::{AtomicU32, Ordering},
        },
        time::Duration,
    };
    use tokio::{sync::Semaphore, time::timeout};

    /// How long a details read may wait while a flush is under way.
    const ANSWERED_WITHIN: Duration = Duration::from_secs(1);

    /// The one `@context` the tests count hits of.
    fn context_url() -> IriBuf {
        IriBuf::new("https://example.com/context.jsonld".to_owned()).expect("valid URL")
    }

    /// A store that never accepts a write, counting the attempts made.
    struct UnreachableStore {
        /// How many flush attempts reached the store.
        attempts: Arc<AtomicU32>,
    }

    /// The writer of a store that never accepts a write.
    struct RefusingWriter {
        /// How many flush attempts reached the store.
        attempts: Arc<AtomicU32>,
    }

    impl ContextHitStore for UnreachableStore {
        fn hit_writer(&self) -> ContextHitWriterFuture<'_> {
            let attempts = Arc::clone(&self.attempts);
            Box::pin(async move { Ok(Box::new(RefusingWriter { attempts }) as Box<dyn ContextHitWriter>) })
        }
    }

    impl ContextHitWriter for RefusingWriter {
        fn flush_hits<'a>(&'a mut self, _deltas: &'a [HitDelta]) -> ContextHitStoreFuture<'a> {
            self.attempts.fetch_add(1, Ordering::Relaxed);
            Box::pin(async { Err(ContextRegistryError::Persistence(PersistenceFailure::Unavailable)) })
        }
    }

    /// A flush of one counted hit into a store that refuses every write, with
    /// the counter and the store kept for inspection.
    fn unreachable_flush() -> (ContextHitFlush, Arc<HitCounter>, Arc<UnreachableStore>) {
        let counter = Arc::new(HitCounter::new());
        counter.bump(&context_url());
        let store = Arc::new(UnreachableStore {
            attempts: Arc::new(AtomicU32::new(0)),
        });
        let flush = ContextHitFlush::new(Arc::clone(&counter), Arc::clone(&store) as Arc<dyn ContextHitStore>, Duration::from_millis(1));
        (flush, counter, store)
    }

    /// A store that hands out a writer only once the test lets it, as a store
    /// whose one background connection other work holds does, and keeps the
    /// counts every write added.
    struct HeldStore {
        /// One permit per writer the test lets the store hand out.
        connections: Arc<Semaphore>,
        /// The stored count of every `@context`, as the writes left it.
        stored: Arc<Mutex<Vec<HitDelta>>>,
    }

    /// The writer of a [`HeldStore`].
    struct StoringWriter {
        /// The stored counts the writes add to.
        stored: Arc<Mutex<Vec<HitDelta>>>,
    }

    impl ContextHitStore for HeldStore {
        fn hit_writer(&self) -> ContextHitWriterFuture<'_> {
            Box::pin(async move {
                self.connections.acquire().await.expect("the semaphore is never closed").forget();
                Ok(Box::new(StoringWriter {
                    stored: Arc::clone(&self.stored),
                }) as Box<dyn ContextHitWriter>)
            })
        }
    }

    impl ContextHitWriter for StoringWriter {
        fn flush_hits<'a>(&'a mut self, deltas: &'a [HitDelta]) -> ContextHitStoreFuture<'a> {
            self.stored.lock().expect("the stored counts are not poisoned").extend_from_slice(deltas);
            Box::pin(async { Ok(()) })
        }
    }

    impl HeldStore {
        /// The stored count of `url`.
        fn stored(&self, url: &IriBuf) -> u64 {
            self.stored
                .lock()
                .expect("the stored counts are not poisoned")
                .iter()
                .filter(|delta| &delta.url == url)
                .map(|delta| delta.count)
                .sum()
        }
    }

    /// The `numberOfHits` a details read of `url` answers: its stored count
    /// plus the pending one, read under the gate the reads take, within
    /// [`ANSWERED_WITHIN`].
    async fn details_read(counter: &HitCounter, store: &HeldStore, url: &IriBuf) -> u64 {
        let _flush_held_off = timeout(ANSWERED_WITHIN, counter.read_settled())
            .await
            .expect("a details read does not wait for the flush's connection");
        store.stored(url) + counter.pending(url)
    }

    #[tokio::test]
    async fn a_details_read_counts_a_use_once_before_during_and_after_a_flush_waiting_for_its_connection() {
        let counter = Arc::new(HitCounter::new());
        let store = Arc::new(HeldStore {
            connections: Arc::new(Semaphore::new(0)),
            stored: Arc::default(),
        });
        let flush = ContextHitFlush::new(Arc::clone(&counter), Arc::clone(&store) as Arc<dyn ContextHitStore>, Duration::from_millis(1));
        let url = context_url();
        counter.bump(&url);
        pretty_assertions::assert_eq!(details_read(&counter, &store, &url).await, 1, "before the flush");

        let mut flushing = flush.flush().boxed();
        assert!(poll!(&mut flushing).is_pending(), "the flush waits for its connection");
        pretty_assertions::assert_eq!(details_read(&counter, &store, &url).await, 1, "a list read during the flush");
        pretty_assertions::assert_eq!(details_read(&counter, &store, &url).await, 1, "a serve read during the flush");

        store.connections.add_permits(1);
        flushing.await.expect("the store takes the hits");
        pretty_assertions::assert_eq!(store.stored(&url), 1, "the flush wrote the use");
        pretty_assertions::assert_eq!(details_read(&counter, &store, &url).await, 1, "after the flush");
    }

    #[tokio::test]
    async fn a_flush_with_no_hit_counted_opens_no_writer() {
        let counter = Arc::new(HitCounter::new());
        let store = Arc::new(HeldStore {
            connections: Arc::new(Semaphore::new(0)),
            stored: Arc::default(),
        });
        let flush = ContextHitFlush::new(Arc::clone(&counter), Arc::clone(&store) as Arc<dyn ContextHitStore>, Duration::from_millis(1));

        timeout(ANSWERED_WITHIN, flush.flush())
            .await
            .expect("a flush with nothing to write asks the store for nothing")
            .expect("nothing to write");
    }

    #[tokio::test]
    async fn a_flush_the_store_refuses_reports_the_refusal_and_keeps_every_hit() {
        let (flush, counter, store) = unreachable_flush();

        let flushed = flush.flush().await;

        assert!(
            matches!(flushed, Err(ContextRegistryError::Persistence(PersistenceFailure::Unavailable))),
            "{flushed:?}"
        );
        pretty_assertions::assert_eq!(store.attempts.load(Ordering::Relaxed), 1);
        pretty_assertions::assert_eq!(counter.drain().len(), 1);
    }

    /// An unreachable database must not hold a tenant's teardown open: the
    /// final drain gives up after a bounded number of failures and shutdown
    /// continues without the optional clause 5.13.3.5 counts.
    #[tokio::test]
    async fn the_final_drain_gives_up_rather_than_wedging_shutdown() {
        let (flush, _counter, store) = unreachable_flush();

        timeout(Duration::from_secs(5), flush.drain())
            .await
            .expect("the final drain must terminate against an unreachable store");

        pretty_assertions::assert_eq!(store.attempts.load(Ordering::Relaxed), FINAL_FLUSH_ATTEMPTS);
    }

    /// The deltas the abandoned drain could not write stay in the counter
    /// rather than being dropped on the floor, so nothing is silently lost
    /// while the process is still running.
    #[tokio::test]
    async fn deltas_the_drain_abandoned_are_left_in_the_counter() {
        let (flush, counter, _store) = unreachable_flush();

        flush.drain().await;

        pretty_assertions::assert_eq!(counter.drain().len(), 1);
    }
}
