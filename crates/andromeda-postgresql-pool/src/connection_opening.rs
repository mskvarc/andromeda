//! Handing out a connection of a pool to a caller that found none idle and may
//! have to open one, away from the runtime's run queue.
//!
//! Opening a connection proves the password by SCRAM (RFC 5802), whose key
//! derivation is a few milliseconds of hashing. The driver gives way to the
//! runtime some eight hundred times while it hashes. On a runtime whose workers
//! are all busy each of those waits for every task queued ahead, so the
//! handshake takes seconds and its request passes the acquire deadline, while
//! the server and the hashing both take milliseconds.
//!
//! Two threads of the process run the acquires asked for here instead while
//! their pool has room for one more connection, and nothing else. One that
//! waits, for the server, for a name to resolve or for a holder to hand its
//! connection back, holds neither thread, so any number of callers may wait at
//! once and one unreachable database keeps no other from being reached. The
//! sockets and timers of an opening are those of the runtime it is asked from,
//! which a connection keeps being driven by.

use futures::{
    FutureExt,
    executor::{ThreadPool, ThreadPoolBuilder},
    future::{RemoteHandle, poll_fn},
};
use sqlx::{PgPool, Postgres, pool::PoolConnection};
use std::{io::Error as IoError, sync::LazyLock, task::Poll};
use tokio::{runtime::Handle, time::timeout};
use tracing::Instrument;

/// How many threads run the openings: the second keeps openings going while
/// the first hashes.
const OPENING_THREADS: usize = 2;

/// The threads that run the openings of every pool, started by the first
/// opening, or why they could not be started.
static OPENERS: LazyLock<Result<ThreadPool, IoError>> = LazyLock::new(|| ThreadPoolBuilder::new().pool_size(OPENING_THREADS).name_prefix("pg-open-").create());

/// A connection of `pool`, as [`PgPool::acquire`] hands it out, probed when it
/// was idle. While the pool may still open one it is acquired on the opening
/// threads.
///
/// A caller on a pool whose connections are all open or being opened waits as
/// the task it is asked from, so the connection a holder hands back reaches it
/// without crossing threads twice, which on a saturated pool would cost every
/// write. The pool opens a connection in that task when the holder closes its
/// own instead, when an idle one fails its probe, or when an opening ahead of
/// it fails or is given up.
///
/// When the threads could not be started every acquire runs as the task it is
/// asked from. A caller that stops waiting ends its acquire.
///
/// # Errors
///
/// Returns [`sqlx::Error::PoolTimedOut`] when no connection is handed out
/// within the pool's acquire deadline counted from this call, and the pool's
/// error when one cannot be opened.
pub(crate) async fn acquire_or_open(pool: &PgPool) -> Result<PoolConnection<Postgres>, sqlx::Error> {
    match &*OPENERS {
        Ok(openers) if pool.size() < pool.options().get_max_connections() => acquire_on(openers, pool).await,
        Ok(_) => pool.acquire().await,
        Err(error) => {
            tracing::warn!(%error, "the threads that open connections could not be started, so a request opens its own");
            pool.acquire().await
        }
    }
}

/// A connection of `pool` acquired on `openers`, within the pool's acquire
/// deadline counted from this call. The pool counts its own only from when a
/// thread takes the acquire up, so without this one an acquire queued behind
/// others would wait past it.
///
/// # Errors
///
/// As [`acquire_or_open`].
async fn acquire_on(openers: &ThreadPool, pool: &PgPool) -> Result<PoolConnection<Postgres>, sqlx::Error> {
    timeout(pool.options().get_acquire_timeout(), run_on(openers, pool.acquire()))
        .await
        .unwrap_or(Err(sqlx::Error::PoolTimedOut))
}

/// Run `work` on `openers` with the sockets, timers and tasks of the current
/// runtime and in the current span, and return its answer to wait for.
/// Dropping the answer drops `work` where it stands.
fn run_on<T: Send + 'static>(openers: &ThreadPool, work: impl Future<Output = T> + Send + 'static) -> RemoteHandle<T> {
    let runtime = Handle::current();
    let (work, answer) = work.in_current_span().remote_handle();
    let mut work = Some(Box::pin(work));
    openers.spawn_ok(poll_fn(move |context| {
        // The work is dropped inside the runtime too: a pooled connection
        // dropped outside one cannot go back to its pool.
        let _entered = runtime.enter();
        let polled = work.as_mut().map_or(Poll::Ready(()), |work| work.as_mut().poll(context));
        if polled.is_ready() {
            work = None;
        }
        polled
    }));
    answer
}

#[cfg(test)]
mod tests {
    use crate::{
        connection_opening::{OPENERS, acquire_on, acquire_or_open, run_on},
        pool_options::configure_pool_options,
    };
    use futures::{
        executor::ThreadPoolBuilder,
        future::{join_all, pending},
        poll,
    };
    use pretty_assertions::assert_eq;
    use sqlx::{PgPool, postgres::PgPoolOptions};
    use std::{
        io::Result as IoResult,
        net::SocketAddr,
        pin::pin,
        sync::{Arc, Mutex, mpsc},
        thread,
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::oneshot,
        task::yield_now,
        time::{sleep, timeout},
    };

    /// The server's answer that a session is authenticated.
    const AUTHENTICATED: [u8; 9] = [b'R', 0, 0, 0, 8, 0, 0, 0, 0];

    /// The server's answer that a session waits for a statement, outside a
    /// transaction.
    const READY: [u8; 6] = [b'Z', 0, 0, 0, 5, b'I'];

    /// The body of the next message of `session`, whose length counts itself.
    async fn body(session: &mut TcpStream) -> IoResult<()> {
        let length = usize::try_from(session.read_u32().await?).expect("a message fits in memory");
        let mut rest = vec![0; length.saturating_sub(4)];
        session.read_exact(&mut rest).await?;
        Ok(())
    }

    /// Serve `session` as a server that asks for no password and answers a
    /// client's `Sync`, the one message a pool sends of its own, until the
    /// client goes.
    async fn serve(mut session: TcpStream) -> IoResult<()> {
        body(&mut session).await?;
        session.write_all(&AUTHENTICATED).await?;
        session.write_all(&READY).await?;
        loop {
            let message = session.read_u8().await?;
            body(&mut session).await?;
            if message == b'S' {
                session.write_all(&READY).await?;
            }
        }
    }

    /// The address of a server that serves every session until the test ends.
    async fn server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound listener");
        tokio::spawn(async move {
            while let Ok((session, _client)) = listener.accept().await {
                tokio::spawn(serve(session));
            }
        });
        address
    }

    /// The names of the threads a hook of a pool ran on, in order.
    #[derive(Clone, Default)]
    struct RanOn(Arc<Mutex<Vec<String>>>);

    impl RanOn {
        /// Record the current thread.
        fn record(&self) {
            let name = thread::current().name().unwrap_or_default().to_owned();
            self.0.lock().expect("an unpoisoned record").push(name);
        }

        /// Whether each recorded thread is an opening thread, in order.
        fn opening_threads(&self) -> Vec<bool> {
            let names = self.0.lock().expect("an unpoisoned record");
            names.iter().map(|name| name.starts_with("pg-open-")).collect()
        }
    }

    /// The options of a pool of one connection.
    fn pool_of_one() -> PgPoolOptions {
        configure_pool_options(1, Duration::from_secs(30))
    }

    /// The pool `options` describe, of the server at `server`.
    fn pool_of(server: SocketAddr, options: PgPoolOptions) -> PgPool {
        options
            .connect_lazy(&format!("postgres://andromeda@{server}/andromeda?sslmode=disable"))
            .expect("a lazy pool")
    }

    #[tokio::test]
    async fn a_pool_without_a_connection_opens_its_first_on_an_opening_thread() {
        let opened_on = RanOn::default();
        let record = opened_on.clone();
        let options = pool_of_one().after_connect(move |_connection, _metadata| {
            record.record();
            Box::pin(async { Ok(()) })
        });
        let pool = pool_of(server().await, options);
        let connection = acquire_or_open(&pool).await;
        assert!(connection.is_ok(), "{connection:?}");
        assert_eq!(opened_on.opening_threads(), [true]);
    }

    /// The pool asks its `before_acquire` hook of an idle connection on the
    /// thread that takes it.
    #[tokio::test]
    async fn a_connection_handed_back_to_a_full_pool_is_taken_by_the_waiting_task() {
        let taken_on = RanOn::default();
        let record = taken_on.clone();
        let options = pool_of_one().before_acquire(move |_connection, _metadata| {
            record.record();
            Box::pin(async { Ok(true) })
        });
        let pool = pool_of(server().await, options);
        let holder = acquire_or_open(&pool).await.expect("the server admits the session");
        let mut waiter = pin!(acquire_or_open(&pool));
        assert!(poll!(&mut waiter).is_pending(), "the one connection is held");
        drop(holder);
        let connection = waiter.await;
        assert!(connection.is_ok(), "{connection:?}");
        assert_eq!(taken_on.opening_threads(), [false]);
    }

    /// The opening thread is held for as long as the test runs, so the acquire
    /// is never taken up and the pool never counts its own deadline.
    #[tokio::test]
    async fn an_acquire_queued_for_an_opening_thread_ends_at_the_acquire_deadline() {
        let openers = ThreadPoolBuilder::new().pool_size(1).create().expect("the thread starts");
        let (held, until_let_go) = mpsc::channel::<()>();
        openers.spawn_ok(async move {
            assert!(until_let_go.recv().is_err(), "the thread is let go by dropping its sender");
        });
        let pool = configure_pool_options(1, Duration::from_millis(50))
            .connect_lazy("postgres://unreachable.invalid/none")
            .expect("a lazy pool");
        let refused = timeout(Duration::from_secs(30), acquire_on(&openers, &pool))
            .await
            .expect("the acquire ends at its own deadline");
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut)), "{refused:?}");
        drop(held);
    }

    /// The runtime's one worker is held until the work ends, so work queued on
    /// it would never run past its first yield.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn work_that_gives_way_many_times_ends_while_every_worker_is_busy() {
        let openers = OPENERS.as_ref().expect("the threads start");
        let (ended, until_ended) = mpsc::channel::<()>();
        let (held, until_held) = mpsc::channel::<()>();
        let worker = tokio::spawn(async move {
            held.send(()).expect("the test waits for the worker");
            until_ended.recv().expect("the work ends");
        });
        until_held.recv().expect("the worker is held");
        let rounds = run_on(openers, async move {
            for _ in 0..819 {
                yield_now().await;
            }
            ended.send(()).expect("the worker waits for the work");
            819
        })
        .await;
        assert_eq!(rounds, 819);
        worker.await.expect("the worker is let go");
    }

    /// Far more openings than any thread pool has threads wait at once, and
    /// one asked after them all still ends, with a timer of the runtime.
    #[tokio::test]
    async fn openings_that_wait_hold_no_thread() {
        let openers = OPENERS.as_ref().expect("the threads start");
        let waiting = join_all((0..2_000).map(|_| run_on(openers, pending::<()>())));
        let last = run_on(openers, sleep(Duration::from_millis(1)));
        tokio::select! {
            biased;
            _ = waiting => panic!("a pending opening never ends"),
            () = last => {}
        }
    }

    #[tokio::test]
    async fn a_caller_that_stops_waiting_drops_its_opening() {
        let openers = OPENERS.as_ref().expect("the threads start");
        let (held, dropped) = oneshot::channel::<()>();
        let stopped = timeout(
            Duration::from_millis(1),
            run_on(openers, async move {
                let _held = held;
                pending::<()>().await;
            }),
        )
        .await;
        assert!(stopped.is_err(), "the opening never ends by itself");
        assert!(dropped.await.is_err(), "what the opening held is dropped with it");
    }

    #[tokio::test]
    async fn a_connection_that_cannot_be_opened_fails_as_the_pool_fails() {
        let pool = configure_pool_options(1, Duration::from_millis(50))
            .connect_lazy("postgres://unreachable.invalid/none")
            .expect("a lazy pool");
        let refused = acquire_or_open(&pool).await;
        assert!(matches!(refused, Err(sqlx::Error::PoolTimedOut | sqlx::Error::Io(_))), "{refused:?}");
        timeout(Duration::from_secs(5), async {
            while pool.size() > 0 {
                yield_now().await;
            }
        })
        .await
        .expect("the failed opening gives its place in the pool back");
    }
}
