//! Decoding a large request payload beside the asynchronous executor.
//!
//! Parsing a payload into a JSON tree and decoding it into its domain type is
//! pure CPU work proportional to the payload. Run inside an asynchronous task,
//! a payload of tens of megabytes holds one executor worker for seconds, and
//! every unrelated request queued on that worker waits with it. A payload at or
//! above the threshold the HTTP stack publishes is therefore decoded on the
//! blocking pool, and a smaller one inline, where a thread hand-off would cost
//! more than the decode. A reading that awaits work of its own between its
//! stretches of decoding, as the JSON-LD processor reading the members of a
//! body is, is driven to completion on the blocking pool the same way, under
//! one permit for all of it. A reading costlier than a decode of its payload
//! is weighed by the length of the payload whose decode would cost as much.
//!
//! The permit belongs to the job on the blocking pool, not to the request
//! awaiting it. A request dropped while its job runs (by the request deadline,
//! a client that goes away or a stream reset) cannot stop the job, which runs
//! to its end, so the permit stays taken until then and the cap holds for the
//! work actually running.

use andromeda_failure_classification::{classified_report::ClassifiedReport, internal_failure_summary::InternalFailureSummary};
use std::{num::NonZeroUsize, sync::Arc};
use thiserror::Error;
use tokio::{
    runtime::Handle,
    sync::{AcquireError, OwnedSemaphorePermit, Semaphore},
    task::{JoinError, JoinHandle, spawn_blocking},
};

/// How a request payload is decoded beside the executor, carried as a request
/// extension: the payload size from which it leaves the executor, and the
/// permits every such decode of the process shares.
///
/// A decode costs memory in proportion to its payload while it runs, so the
/// number running at once is capped: a payload waiting for a permit holds
/// only its bytes. A request carrying no policy (a router assembled without the
/// stack, as in a unit test) decodes every payload inline.
#[derive(Clone, Debug)]
pub struct BlockingDecodePolicy {
    /// The payload size, in bytes, from which a decode leaves the executor.
    threshold: usize,
    /// The permits the decodes beside the executor share.
    permits: Arc<Semaphore>,
}

impl BlockingDecodePolicy {
    /// A policy decoding payloads of `threshold` bytes or more beside the
    /// executor, at most `concurrent` of them at once.
    #[must_use]
    pub fn new(threshold: usize, concurrent: NonZeroUsize) -> BlockingDecodePolicy {
        BlockingDecodePolicy {
            threshold,
            permits: Arc::new(Semaphore::new(concurrent.get())),
        }
    }

    /// The payload size from which a decode leaves the executor.
    #[must_use]
    pub const fn threshold_bytes(&self) -> usize {
        self.threshold
    }

    /// Where a payload of `payload_bytes` is decoded: on the blocking pool
    /// from the threshold, on the calling task below it.
    const fn site(&self, payload_bytes: usize) -> DecodeSite {
        if payload_bytes >= self.threshold {
            DecodeSite::BlockingPool
        } else {
            DecodeSite::CallingTask
        }
    }
}

/// Where a payload is decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DecodeSite {
    /// On the task awaiting the decode.
    CallingTask,
    /// On the blocking pool, once a permit is free.
    BlockingPool,
}

/// Where a payload of `payload_bytes` is decoded under `policy`; under no
/// policy, on the calling task.
pub(crate) fn decode_site(policy: Option<&BlockingDecodePolicy>, payload_bytes: usize) -> DecodeSite {
    policy.map_or(DecodeSite::CallingTask, |policy| policy.site(payload_bytes))
}

/// The decode beside the executor ended without an outcome.
#[derive(Debug, Error)]
pub enum DecodeTaskFailure {
    /// The blocking task panicked or the runtime shut down beneath it.
    #[error("the request payload decoding task did not complete: {0}")]
    Join(#[from] JoinError),
    /// The decode permits were closed, which only a shutdown does.
    #[error("the request payload decoding permits are closed: {0}")]
    PermitsClosed(#[from] AcquireError),
}

impl DecodeTaskFailure {
    /// The clause 5.5.6 `InternalError` this failure is answered with.
    #[must_use]
    pub fn report(&self) -> ClassifiedReport {
        ClassifiedReport::internal(self, InternalFailureSummary::REQUEST_DECODING)
    }
}

/// Run `decode` over a payload of `payload_bytes`: on the blocking pool, once a
/// permit is free, when the payload reaches the policy's threshold, and inline
/// otherwise.
///
/// # Errors
///
/// Returns [`DecodeTaskFailure`] when the blocking task ends without handing
/// back the decode's outcome.
pub async fn decode_payload<T, F>(policy: Option<&BlockingDecodePolicy>, payload_bytes: usize, decode: F) -> Result<T, DecodeTaskFailure>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match permit_beside_executor(policy, payload_bytes).await? {
        Some(permit) => Ok(spawn_under(permit, decode).await?),
        None => Ok(decode()),
    }
}

/// Run the reading `read` starts, which awaits work of its own between its
/// stretches of decoding and weighs `work_bytes`, the length of a payload
/// whose decode costs as much: driven to completion on the blocking pool, once
/// a permit is free, when the weight reaches the policy's threshold, and
/// awaited on the calling task otherwise.
///
/// # Errors
///
/// Returns [`DecodeTaskFailure`] when the blocking task ends without handing
/// back the reading's outcome.
pub async fn read_payload<T, F, R>(policy: Option<&BlockingDecodePolicy>, work_bytes: usize, read: F) -> Result<T, DecodeTaskFailure>
where
    T: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
    R: Future<Output = T>,
{
    match permit_beside_executor(policy, work_bytes).await? {
        Some(permit) => {
            let runtime = Handle::current();
            Ok(spawn_under(permit, move || runtime.block_on(read())).await?)
        }
        None => Ok(read().await),
    }
}

/// Run `job` on the blocking pool, holding `permit` until the job ends,
/// whether it returns or panics, however long after the request awaiting it
/// is dropped.
fn spawn_under<T, F>(permit: OwnedSemaphorePermit, job: F) -> JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    spawn_blocking(move || {
        let outcome = job();
        drop(permit);
        outcome
    })
}

/// The permit a payload of `payload_bytes` is decoded beside the executor
/// under, once one is free; `None` for a payload decoded on the calling task.
///
/// # Errors
///
/// Returns the closing of the permits, which only a shutdown does.
async fn permit_beside_executor(policy: Option<&BlockingDecodePolicy>, payload_bytes: usize) -> Result<Option<OwnedSemaphorePermit>, AcquireError> {
    let Some(policy) = policy else {
        return Ok(None);
    };
    match policy.site(payload_bytes) {
        DecodeSite::BlockingPool => Arc::clone(&policy.permits).acquire_owned().await.map(Some),
        DecodeSite::CallingTask => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use crate::blocking_decode::{BlockingDecodePolicy, DecodeTaskFailure, decode_payload, read_payload};
    use andromeda_ngsi_ld_problem_details::error_type::NgsiLdErrorType;
    use std::{
        num::NonZeroUsize,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread::{self, ThreadId},
        time::Duration,
    };
    use tokio::{
        sync::oneshot,
        task::{JoinSet, yield_now},
    };

    /// A policy leaving the executor from `threshold` bytes, one decode at a
    /// time.
    fn policy(threshold: usize) -> BlockingDecodePolicy {
        BlockingDecodePolicy::new(threshold, NonZeroUsize::MIN)
    }

    /// The name of the thread a decode ran on.
    async fn decoding_thread(policy: Option<&BlockingDecodePolicy>, payload_bytes: usize) -> Option<String> {
        decode_payload(policy, payload_bytes, || thread::current().name().map(str::to_owned))
            .await
            .expect("the decode completes")
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_payload_below_the_threshold_is_decoded_on_the_calling_thread() {
        let caller = thread::current().name().map(str::to_owned);
        pretty_assertions::assert_eq!(decoding_thread(Some(&policy(1024)), 1023).await, caller);
        pretty_assertions::assert_eq!(decoding_thread(None, usize::MAX).await, caller);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_payload_at_the_threshold_is_decoded_on_another_thread() {
        let caller = thread::current().name().map(str::to_owned);
        assert_ne!(decoding_thread(Some(&policy(1024)), 1024).await, caller);
    }

    /// The thread a reading that awaits between its stretches ran on, and
    /// the thread it resumed on after awaiting.
    async fn reading_threads(policy: Option<&BlockingDecodePolicy>, payload_bytes: usize) -> (ThreadId, ThreadId) {
        read_payload(policy, payload_bytes, || async {
            let started = thread::current().id();
            yield_now().await;
            (started, thread::current().id())
        })
        .await
        .expect("the reading completes")
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_reading_below_the_threshold_runs_on_the_calling_thread() {
        let caller = thread::current().id();
        pretty_assertions::assert_eq!(reading_threads(Some(&policy(1024)), 1023).await, (caller, caller));
        pretty_assertions::assert_eq!(reading_threads(None, usize::MAX).await, (caller, caller));
    }

    /// The reading is driven to completion on the thread it started on, its
    /// awaits included, so no stretch of it runs on the executor.
    #[tokio::test(flavor = "current_thread")]
    async fn a_reading_at_the_threshold_runs_and_resumes_on_another_thread() {
        let caller = thread::current().id();
        let (started, resumed) = reading_threads(Some(&policy(1024)), 1024).await;
        assert_ne!(started, caller);
        pretty_assertions::assert_eq!(resumed, started);
    }

    /// The permit is freed when the job panics.
    #[tokio::test(flavor = "current_thread")]
    async fn a_panicking_decode_is_an_internal_failure() {
        let policy = policy(0);
        let failure = decode_payload(Some(&policy), 1, || -> u8 { panic!("decoder bug") })
            .await
            .expect_err("the panic is caught");
        pretty_assertions::assert_eq!(failure.report().error_type(), NgsiLdErrorType::InternalError);
        pretty_assertions::assert_eq!(policy.permits.available_permits(), 1);
    }

    /// The permit is freed when the job panics.
    #[tokio::test(flavor = "current_thread")]
    async fn a_panicking_reading_is_an_internal_failure() {
        let policy = policy(0);
        let failure = read_payload::<u8, _, _>(Some(&policy), 1, || async { panic!("reader bug") })
            .await
            .expect_err("the panic is caught");
        pretty_assertions::assert_eq!(failure.report().error_type(), NgsiLdErrorType::InternalError);
        pretty_assertions::assert_eq!(policy.permits.available_permits(), 1);
    }

    /// A job that reports on `started` that it runs, then runs until
    /// `release` is sent to.
    fn held_job(started: oneshot::Sender<()>, release: mpsc::Receiver<()>) -> Box<dyn FnOnce() + Send> {
        Box::new(move || {
            started.send(()).expect("the test awaits the start");
            release.recv().expect("the test releases the job");
        })
    }

    /// Assert that the request `start` makes, under a policy of one permit
    /// with a held job, keeps the permit taken after it is cancelled while the
    /// job runs, and that the permit is freed once the job ends.
    async fn assert_the_job_holds_the_permit_past_its_request<R>(start: impl FnOnce(BlockingDecodePolicy, Box<dyn FnOnce() + Send>) -> R)
    where
        R: Future<Output = Result<(), DecodeTaskFailure>> + Send + 'static,
    {
        let policy = policy(0);
        let (started, running) = oneshot::channel();
        let (release, released) = mpsc::channel();
        let request = tokio::spawn(start(policy.clone(), held_job(started, released)));
        running.await.expect("the job starts");
        request.abort();
        assert!(request.await.expect_err("the request is cancelled").is_cancelled());
        pretty_assertions::assert_eq!(policy.permits.available_permits(), 0);
        release.send(()).expect("the job waits for its release");
        decode_payload(Some(&policy), 1, || ()).await.expect("the next decode takes the freed permit");
        pretty_assertions::assert_eq!(policy.permits.available_permits(), 1);
    }

    /// A request dropped while its decode runs, as the request deadline or a
    /// client going away drops it, leaves the decode running on the blocking
    /// pool, still counted against the permits.
    #[tokio::test(flavor = "current_thread")]
    async fn a_cancelled_decode_holds_its_permit_until_the_decode_ends() {
        assert_the_job_holds_the_permit_past_its_request(|policy, job| async move { decode_payload(Some(&policy), 1, job).await }).await;
    }

    /// A request dropped while its reading runs leaves the reading running on
    /// the blocking pool, still counted against the permits.
    #[tokio::test(flavor = "current_thread")]
    async fn a_cancelled_reading_holds_its_permit_until_the_reading_ends() {
        assert_the_job_holds_the_permit_past_its_request(|policy, job| async move { read_payload(Some(&policy), 1, move || async move { job() }).await }).await;
    }

    /// No more decodes run beside the executor at once than the policy has
    /// permits for, however many payloads arrive together.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_decodes_never_exceed_the_permits() {
        let two = BlockingDecodePolicy::new(0, NonZeroUsize::MIN.saturating_add(1));
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut decodes = JoinSet::new();
        for _ in 0..8 {
            let (two, running, peak) = (two.clone(), Arc::clone(&running), Arc::clone(&peak));
            decodes.spawn(async move {
                decode_payload(Some(&two), 1, move || {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(20));
                    running.fetch_sub(1, Ordering::SeqCst);
                })
                .await
            });
        }
        while let Some(decoded) = decodes.join_next().await {
            decoded.expect("the task completes").expect("the decode completes");
        }
        assert!(peak.load(Ordering::SeqCst) <= 2, "{} decodes ran at once", peak.load(Ordering::SeqCst));
    }
}
