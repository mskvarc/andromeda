//! Serving one accepted connection to its end.
//!
//! A connection ends by itself, or is shut down gracefully for one of two
//! reasons: the listener is draining, or the connection has been idle for the
//! idle bound. A graceful shutdown never cuts a request off: HTTP/1.1 closes
//! once the response in flight is sent, and HTTP/2 sends a GOAWAY and closes
//! once its open streams are done (RFC 9113 section 6.8), so a client never
//! sees a connection vanish under a request it already sent.

use crate::connection_clock::ConnectionClock;
use std::{
    future::Future,
    pin::{Pin, pin},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

/// Serve `connection` until it ends, shutting it down with
/// `graceful_shutdown` once `draining` changes or is dropped, or once the
/// connection has been idle on `clock` for `idle`, which the configuration
/// holds positive.
///
/// The idle timer reads `clock` when it fires, so a request beginning or
/// ending wakes nothing. When it fires on a connection whose idle bound has
/// run out, the connection is shut down; otherwise the timer is set again for
/// what is left of an idle connection's bound, or for `idle` on any other. An
/// idle connection therefore closes exactly `idle` after its last response,
/// and one that stays busy costs a timer fire per `idle`. The timer waits for
/// spans rather than instants, so an idle bound longer than the clock can
/// represent only means the connection is never shut down for idleness.
pub(crate) async fn serve_until_closed<C, E>(
    connection: C,
    graceful_shutdown: fn(Pin<&mut C>),
    clock: ConnectionClock,
    idle: Duration,
    mut draining: watch::Receiver<()>,
) -> Result<(), E>
where
    C: Future<Output = Result<(), E>>,
{
    let mut connection = pin!(connection);
    let mut drained = pin!(draining.changed());
    let mut timer = pin!(sleep(clock.phase().idle_remaining(idle, Instant::now()).unwrap_or(idle)));
    loop {
        tokio::select! {
            biased;
            ended = connection.as_mut() => return ended,
            _ = drained.as_mut() => break,
            () = timer.as_mut() => {
                let remaining = clock.phase().idle_remaining(idle, Instant::now());
                if remaining.is_some_and(|left| left.is_zero()) {
                    break;
                }
                timer.set(sleep(remaining.unwrap_or(idle)));
            }
        }
    }
    graceful_shutdown(connection.as_mut());
    connection.await
}

#[cfg(test)]
mod tests {
    use crate::{connection_clock::ConnectionClock, connection_lifetime::serve_until_closed};
    use std::{
        future::Future,
        pin::{Pin, pin},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        task::{Context, Poll, Wake, Waker},
        time::Duration,
    };
    use tokio::{
        sync::watch,
        task::yield_now,
        time::{Instant, advance},
    };

    const IDLE: Duration = Duration::from_secs(180);

    /// The idle bound less the timer's resolution: the last moment the timer
    /// tells apart from the bound itself.
    const SHORT_OF_IDLE: Duration = IDLE.saturating_sub(Duration::from_millis(1));

    /// Four decades, longer than the farthest deadline the timer sets, so a
    /// timer waiting for a bound the clock cannot represent fires within it.
    const FOUR_DECADES: Duration = Duration::from_hours(40 * 365 * 24);

    /// A waker that counts how often it is woken.
    #[derive(Default)]
    struct WakeCount(AtomicUsize);

    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A connection that ends as soon as it is shut down gracefully, and
    /// records the shutdown.
    struct Connection {
        /// Whether the connection was shut down.
        shut_down: Arc<AtomicBool>,
    }

    impl Future for Connection {
        type Output = Result<(), ()>;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), ()>> {
            if self.shut_down.load(Ordering::Relaxed) {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        }
    }

    fn shut_down(connection: Pin<&mut Connection>) {
        connection.get_mut().shut_down.store(true, Ordering::Relaxed);
    }

    /// Advance the clock by `step`, then let the served task handle the
    /// timers due by then. `advance` yields once after moving the clock, and
    /// the served task sees a timer that fell due at the new instant only at
    /// the next yield.
    async fn advance_and_settle(step: Duration) {
        advance(step).await;
        yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_connection_is_shut_down_at_the_idle_bound() {
        let clock = ConnectionClock::opened();
        drop(clock.request_began());
        let went_idle = Instant::now();
        let shut = Arc::new(AtomicBool::new(false));
        let (_drain, draining) = watch::channel(());
        let served = serve_until_closed(Connection { shut_down: Arc::clone(&shut) }, shut_down, clock, IDLE, draining);

        assert_eq!(served.await, Ok(()));
        assert!(shut.load(Ordering::Relaxed));
        assert_eq!(went_idle.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_beginning_while_idle_restarts_the_idle_bound_when_it_ends() {
        let clock = ConnectionClock::opened();
        drop(clock.request_began());
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock.clone(),
            IDLE,
            draining,
        ));
        advance(IDLE / 2).await;
        let request = clock.request_began();
        advance(IDLE * 2).await;
        assert!(!served.is_finished());
        let ended = Instant::now();
        drop(request);

        assert_eq!(served.await.ok(), Some(Ok(())));
        assert_eq!(ended.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_opening_is_not_shut_down_for_idleness() {
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            ConnectionClock::opened(),
            IDLE,
            draining,
        ));
        advance(IDLE * 2).await;
        assert!(!served.is_finished());
        served.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_draining_listener_shuts_a_busy_connection_down() {
        let clock = ConnectionClock::opened();
        let request = clock.request_began();
        let shut = Arc::new(AtomicBool::new(false));
        let (drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection { shut_down: Arc::clone(&shut) },
            shut_down,
            clock,
            IDLE,
            draining,
        ));
        drain.send_modify(|()| {});

        assert_eq!(served.await.ok(), Some(Ok(())));
        assert!(shut.load(Ordering::Relaxed));
        drop(request);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_going_idle_after_serving_began_is_shut_down_at_the_idle_bound() {
        let clock = ConnectionClock::opened();
        let request = clock.request_began();
        let shut = Arc::new(AtomicBool::new(false));
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection { shut_down: Arc::clone(&shut) },
            shut_down,
            clock,
            IDLE,
            draining,
        ));
        // Armed while the request is in flight, the timer fires before the
        // idle bound and has to be set again for it.
        yield_now().await;
        advance(IDLE / 3).await;
        let went_idle = Instant::now();
        drop(request);
        advance_and_settle(SHORT_OF_IDLE).await;
        assert!(!served.is_finished());

        assert_eq!(served.await.ok(), Some(Ok(())));
        assert!(shut.load(Ordering::Relaxed));
        assert_eq!(went_idle.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_longer_than_the_idle_bound_keeps_its_connection() {
        let clock = ConnectionClock::opened();
        let request = clock.request_began();
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock,
            IDLE,
            draining,
        ));
        yield_now().await;
        for _ in 0..2 {
            advance_and_settle(IDLE).await;
            assert!(!served.is_finished());
        }
        let ended = Instant::now();
        drop(request);
        advance_and_settle(SHORT_OF_IDLE).await;
        assert!(!served.is_finished());

        assert_eq!(served.await.ok(), Some(Ok(())));
        assert_eq!(ended.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_request_restarts_the_idle_bound() {
        let clock = ConnectionClock::opened();
        let first = clock.request_began();
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock.clone(),
            IDLE,
            draining,
        ));
        let answered = Instant::now();
        drop(first);
        advance(IDLE / 2).await;
        let second = clock.request_began();
        advance(IDLE / 2).await;
        drop(second);
        advance_and_settle(SHORT_OF_IDLE).await;
        assert!(!served.is_finished());

        assert_eq!(served.await.ok(), Some(Ok(())));
        assert_eq!(answered.elapsed(), IDLE * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_waiting_for_a_head_is_not_shut_down_when_its_idle_timer_fires() {
        let clock = ConnectionClock::opened();
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock.clone(),
            IDLE,
            draining,
        ));
        yield_now().await;
        for _ in 0..2 {
            advance_and_settle(IDLE).await;
            assert!(!served.is_finished());
        }
        drop(clock.request_began());
        clock.head_began();
        for _ in 0..2 {
            advance_and_settle(IDLE).await;
            assert!(!served.is_finished());
        }
        served.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_bound_past_what_the_clock_can_represent_never_shuts_the_connection_down() {
        let clock = ConnectionClock::opened();
        let request = clock.request_began();
        let (_drain, draining) = watch::channel(());
        let served = tokio::spawn(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock,
            Duration::MAX,
            draining,
        ));
        yield_now().await;
        advance_and_settle(FOUR_DECADES).await;
        assert!(!served.is_finished());
        drop(request);
        advance_and_settle(FOUR_DECADES).await;
        assert!(!served.is_finished());
        served.abort();
    }

    /// Polled by hand over a connection that never wakes it and a listener
    /// that never drains, so any wake could only come from the clock.
    #[tokio::test(start_paused = true)]
    async fn no_phase_change_wakes_the_connection_task() {
        let clock = ConnectionClock::opened();
        let (_drain, draining) = watch::channel(());
        let mut served = pin!(serve_until_closed(
            Connection {
                shut_down: Arc::new(AtomicBool::new(false)),
            },
            shut_down,
            clock.clone(),
            IDLE,
            draining,
        ));
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(Arc::clone(&count));
        let mut context = Context::from_waker(&waker);
        assert!(served.as_mut().poll(&mut context).is_pending());
        let request = clock.request_began();
        assert!(served.as_mut().poll(&mut context).is_pending());
        drop(request);
        assert!(served.as_mut().poll(&mut context).is_pending());
        clock.head_began();
        assert!(served.as_mut().poll(&mut context).is_pending());

        assert_eq!(count.0.load(Ordering::Relaxed), 0);
    }
}
