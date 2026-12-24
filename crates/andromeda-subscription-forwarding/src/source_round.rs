//! Going from one source with work due to the next, each for a bounded time.
//!
//! The sources are visited in rounds, in the order of their registrations'
//! identifiers and a bounded number beside each other. A visit ends when nothing
//! is left to send the source, when the source gives no verdict, or when its
//! share of the round is used up. A source whose share was used up with work
//! left is visited again in the next round, and one that gave no verdict is not
//! visited again in the same walk. So a source that does not answer costs a walk
//! one request, and one with a long backlog is sent all of it that the time of
//! the walk allows without holding up the others.
//!
//! A walk that runs out of time stops between two sources, and the next one goes
//! on from there, so the sources at the end of the order are reached however
//! many hang at its beginning.

use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use futures::{TryStreamExt, future::BoxFuture, stream};
use std::{
    collections::HashSet,
    sync::{
        Mutex,
        PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// How the visit of a source ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VisitEnd {
    /// Nothing is left to send it.
    Finished,
    /// Its share of the round was used up with work left.
    OutOfTime,
    /// It gave no verdict on what it was sent.
    Withheld,
}

/// Where the walks over the sources stand, kept from one walk to the next.
#[derive(Debug, Default)]
pub(crate) struct WalkPosition(Mutex<Option<Identifier>>);

impl WalkPosition {
    /// The registration visited last.
    fn last(&self) -> Option<Identifier> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Record `registration` as the one visited last.
    fn advance(&self, registration: &Identifier) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(registration.clone()); // clone: the position outlives the walk
    }
}

/// The sources that gave no verdict in the walks of one pass.
#[derive(Debug, Default)]
pub(crate) struct WithholdingSources(Mutex<HashSet<Identifier>>);

impl WithholdingSources {
    /// Whether the source of `registration` is among them.
    fn contains(&self, registration: &Identifier) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).contains(registration)
    }

    /// Add the source of `registration`.
    fn add(&self, registration: Identifier) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(registration);
    }
}

/// How far one round has come.
struct RoundProgress {
    /// The registration the round began after, `None` when it began with the
    /// first.
    began_after: Option<Identifier>,
    /// The registration visited last, `None` before the first of the order.
    after: Option<Identifier>,
    /// Whether the round went on with the first registration after the last.
    passed_the_end: bool,
}

impl RoundProgress {
    /// Whether `registration` was visited at the beginning of the round.
    fn is_closed_by(&self, registration: &Identifier) -> bool {
        self.passed_the_end && self.began_after.as_ref().is_none_or(|began| registration.as_str() > began.as_str())
    }
}

/// A walk over the sources with work of one kind.
pub(crate) struct SourceWalk<'w> {
    /// Where the last walk stopped, which this one moves on.
    pub(crate) position: &'w WalkPosition,
    /// The sources to leave alone, which this walk adds to.
    pub(crate) withholding: &'w WithholdingSources,
    /// How many sources are visited beside each other at most.
    pub(crate) at_once: usize,
    /// When the walk visits no further source.
    pub(crate) until: Instant,
}

impl SourceWalk<'_> {
    /// Visit every source `next` names after another, each as `visit` does,
    /// until none has work left, each of those left gave no verdict, or the time
    /// of the walk has run out.
    ///
    /// # Errors
    ///
    /// Returns the first failure of `next` or `visit`, which ends every visit
    /// under way where it stands.
    pub(crate) async fn run<'s, E: Send>(
        &self,
        next: impl Fn(Option<Identifier>) -> BoxFuture<'s, Result<Option<Identifier>, E>> + Sync,
        visit: impl Fn(Identifier) -> BoxFuture<'s, Result<VisitEnd, E>> + Sync,
    ) -> Result<(), E> {
        let (next, visit) = (&next, &visit);
        loop {
            let left = AtomicBool::new(false);
            let start = self.position.last();
            let round = RoundProgress {
                began_after: start.clone(), // clone: the round moves on from where it began
                after: start,
                passed_the_end: false,
            };
            stream::try_unfold(round, |round| self.step(round, next))
                .try_for_each_concurrent(self.at_once, |registration| {
                    let left = &left;
                    async move {
                        if self.withholding.contains(&registration) {
                            return Ok(());
                        }
                        match visit(registration.clone()).await? {
                            // clone: the visit owns the registration it is for
                            VisitEnd::Finished => {}
                            VisitEnd::OutOfTime => left.store(true, Ordering::Relaxed),
                            VisitEnd::Withheld => self.withholding.add(registration),
                        }
                        Ok(())
                    }
                })
                .await?;
            if !left.into_inner() || Instant::now() >= self.until {
                return Ok(());
            }
        }
    }

    /// The next source of `round`, `None` once each was visited or the time of
    /// the walk has run out.
    async fn step<'s, E>(
        &self,
        mut round: RoundProgress,
        next: &(impl Fn(Option<Identifier>) -> BoxFuture<'s, Result<Option<Identifier>, E>> + Sync),
    ) -> Result<Option<(Identifier, RoundProgress)>, E> {
        while Instant::now() < self.until {
            match next(round.after.clone()).await? {
                // clone: the read owns the registration it goes on after
                Some(registration) if round.is_closed_by(&registration) => return Ok(None),
                Some(registration) => {
                    self.position.advance(&registration);
                    round.after = Some(registration.clone()); // clone: the round goes on after the source it names
                    return Ok(Some((registration, round)));
                }
                None if round.passed_the_end || round.began_after.is_none() => return Ok(None),
                None => {
                    round.after = None;
                    round.passed_the_end = true;
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        reassembly_harness::identifier,
        source_round::{SourceWalk, VisitEnd, WalkPosition, WithholdingSources},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use futures::FutureExt;
    use std::{
        collections::BTreeMap,
        convert::Infallible,
        sync::Mutex,
        time::{Duration, Instant},
    };
    use tokio::time::sleep;

    /// The registration numbered `number`, numbered in the order of the
    /// identifiers.
    fn numbered(number: usize) -> Identifier {
        identifier(&format!("urn:ngsi-ld:ContextSourceRegistration:{number:03}"))
    }

    /// Sources that each hold a number of requests, and the visits they were
    /// paid.
    struct Sources {
        /// How many requests each is still owed.
        owed: Mutex<BTreeMap<String, usize>>,
        /// The registrations visited, in the order they were.
        visited: Mutex<Vec<Identifier>>,
        /// How long each visit takes.
        visit_time: Duration,
    }

    impl Sources {
        /// The sources numbered from 0, owed as many requests as `owed` says.
        fn owed(owed: &[usize], visit_time: Duration) -> Sources {
            Sources {
                owed: Mutex::new(owed.iter().enumerate().map(|(number, owed)| (numbered(number).to_string(), *owed)).collect()),
                visited: Mutex::new(Vec::new()),
                visit_time,
            }
        }

        /// The first source after `after` that is owed anything.
        fn next(&self, after: Option<&Identifier>) -> Option<Identifier> {
            self.owed
                .lock()
                .expect("never poisoned")
                .iter()
                .find(|(registration, owed)| **owed > 0 && after.is_none_or(|after| registration.as_str() > after.as_str()))
                .map(|(registration, _)| identifier(registration))
        }

        /// Send the source of `registration` one request, which it does not
        /// answer when `withholds` says so.
        async fn visit(&self, registration: Identifier, withholds: bool) -> VisitEnd {
            sleep(self.visit_time).await;
            self.visited.lock().expect("never poisoned").push(registration.clone());
            if withholds {
                return VisitEnd::Withheld;
            }
            let mut owed = self.owed.lock().expect("never poisoned");
            let left = owed.get_mut(registration.as_str()).expect("a known source");
            *left -= 1;
            if *left == 0 { VisitEnd::Finished } else { VisitEnd::OutOfTime }
        }

        /// How often the source numbered `number` was visited.
        fn visits(&self, number: usize) -> usize {
            self.visited
                .lock()
                .expect("never poisoned")
                .iter()
                .filter(|visited| **visited == numbered(number))
                .count()
        }

        /// Walk over the sources for `time`, `at_once` beside each other, the
        /// ones numbered as `withholding` says giving no verdict.
        async fn walk(&self, position: &WalkPosition, at_once: usize, time: Duration, withholding: &[usize]) {
            let resting = WithholdingSources::default();
            let withholding: Vec<Identifier> = withholding.iter().copied().map(numbered).collect();
            let walk = SourceWalk {
                position,
                withholding: &resting,
                at_once,
                until: Instant::now() + time,
            };
            let walked: Result<(), Infallible> = walk
                .run(
                    |after| async move { Ok(self.next(after.as_ref())) }.boxed(),
                    |registration| {
                        let withholds = withholding.contains(&registration);
                        async move { Ok(self.visit(registration, withholds).await) }.boxed()
                    },
                )
                .await;
            walked.expect("the walk does not fail");
        }
    }

    /// A walk that runs until no source has work left.
    const LONG_ENOUGH: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_source_with_a_backlog_is_visited_again_until_nothing_is_left() {
        let sources = Sources::owed(&[1, 5, 2], Duration::ZERO);

        sources.walk(&WalkPosition::default(), 2, LONG_ENOUGH, &[]).await;

        pretty_assertions::assert_eq!([sources.visits(0), sources.visits(1), sources.visits(2)], [1, 5, 2]);
    }

    /// Whatever a source that does not answer is owed, a walk sends it one
    /// request, and the other sources are sent everything.
    #[tokio::test]
    async fn a_source_that_gives_no_verdict_is_visited_once() {
        let sources = Sources::owed(&[1_000, 3], Duration::ZERO);

        sources.walk(&WalkPosition::default(), 1, LONG_ENOUGH, &[0]).await;

        pretty_assertions::assert_eq!([sources.visits(0), sources.visits(1)], [1, 3]);
    }

    /// Sources that hang take the time of every walk that begins with them, so a
    /// walk goes on where the last one stopped.
    #[tokio::test]
    async fn a_walk_goes_on_after_the_source_the_last_one_reached() {
        let sources = Sources::owed(&[1_000, 1_000, 1_000, 1_000], Duration::from_millis(40));
        let position = WalkPosition::default();

        for _ in 0..2 {
            sources.walk(&position, 1, Duration::from_millis(60), &[0, 1, 2, 3]).await;
        }

        let visits: Vec<usize> = (0..4).map(|number| sources.visits(number)).collect();
        pretty_assertions::assert_eq!(visits, [1, 1, 1, 1]);
    }
}
