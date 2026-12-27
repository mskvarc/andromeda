//! The bytes of answers the broker holds at once.
//!
//! An answer is read into memory whole before anything is made of it, and is
//! held for as long as a reader still needs its text. The limit on one answer
//! bounds one exchange, but nothing in one exchange bounds how many run at once,
//! so the bytes of every answer count against one budget for the process. An
//! answer is counted as it arrives, and its bytes are given back when its last
//! holder drops it.
//!
//! An answer that would take the count past the budget is refused at once, never
//! queued: one queued while part of it is held would hold budget that others
//! queued the same way wait for.
//!
//! A few large answers that arrive slowly could still fill the budget and refuse
//! every other one meanwhile, the short answer to a write included. So the last
//! part of the budget is kept for small answers.

use std::sync::Arc;
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The most bytes an answer may hold and still take from the part of the budget
/// kept for small answers.
const SMALL_ANSWER: usize = 64 * 1024;

/// The share of the budget kept for small answers, one part in this many.
const KEPT_SHARE: usize = 8;

/// The budget of answer bytes every request of the process shares.
#[derive(Clone, Debug)]
pub struct ResponseBudget {
    /// The bytes any answer may take.
    open: Arc<Semaphore>,
    /// The bytes only a small answer may take.
    kept: Arc<Semaphore>,
    /// The most bytes held at once.
    capacity: usize,
}

/// The budget had no room for more of an answer.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the answers the broker holds leave no room for more in the {capacity} bytes it holds at once")]
pub struct ResponseBudgetSpent {
    /// The budget in bytes.
    pub capacity: usize,
}

impl ResponseBudget {
    /// A budget holding at most `capacity` bytes at once, an eighth of them kept
    /// for small answers, or as much as leaves room for an answer of `largest`
    /// bytes beside them.
    #[must_use]
    pub fn new(capacity: usize, largest: usize) -> ResponseBudget {
        let capacity = capacity.min(Semaphore::MAX_PERMITS);
        let kept = (capacity / KEPT_SHARE).min(capacity.saturating_sub(largest));
        ResponseBudget {
            open: Arc::new(Semaphore::new(capacity - kept)),
            kept: Arc::new(Semaphore::new(kept)),
            capacity,
        }
    }

    /// The bytes the budget has room for now.
    #[must_use]
    pub fn available(&self) -> usize {
        self.open.available_permits().saturating_add(self.kept.available_permits())
    }

    /// A holding of no bytes yet.
    pub(crate) const fn holding(&self) -> HeldBytes<'_> {
        HeldBytes {
            budget: self,
            open: None,
            kept: None,
        }
    }
}

/// The bytes one answer holds while it arrives.
#[derive(Debug)]
pub(crate) struct HeldBytes<'b> {
    /// The budget they are taken from.
    budget: &'b ResponseBudget,
    /// The bytes taken from the part any answer may take.
    open: Option<OwnedSemaphorePermit>,
    /// The bytes taken from the part kept for small answers.
    kept: Option<OwnedSemaphorePermit>,
}

/// The bytes an answer holds once it has arrived, given back when this is
/// dropped.
#[derive(Debug)]
pub(crate) struct HeldAnswer {
    /// The bytes taken from the part any answer may take.
    _open: Option<OwnedSemaphorePermit>,
    /// The bytes taken from the part kept for small answers.
    _kept: Option<OwnedSemaphorePermit>,
}

impl HeldBytes<'_> {
    /// Take `bytes` more, which make the answer one of `total` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ResponseBudgetSpent`] when the budget has no room for them.
    pub(crate) fn take(&mut self, bytes: usize, total: usize) -> Result<(), ResponseBudgetSpent> {
        let spent = ResponseBudgetSpent {
            capacity: self.budget.capacity,
        };
        // One acquisition takes no more than `u32::MAX` permits.
        let mut left = bytes;
        while left > 0 {
            let part = u32::try_from(left).unwrap_or(u32::MAX);
            self.take_part(part, total).ok_or(spent)?;
            left -= part as usize;
        }
        Ok(())
    }

    /// Take `bytes` more for an answer of `total` bytes, from the part any answer may
    /// take or else, for a small one, from the part kept for those. `None` where
    /// neither has room.
    fn take_part(&mut self, bytes: u32, total: usize) -> Option<()> {
        if let Ok(taken) = Arc::clone(&self.budget.open).try_acquire_many_owned(bytes) {
            add(&mut self.open, taken);
            return Some(());
        }
        if total > SMALL_ANSWER {
            return None;
        }
        let taken = Arc::clone(&self.budget.kept).try_acquire_many_owned(bytes).ok()?;
        add(&mut self.kept, taken);
        Some(())
    }

    /// The bytes taken, held on for the whole answer.
    pub(crate) fn into_held(self) -> HeldAnswer {
        HeldAnswer {
            _open: self.open,
            _kept: self.kept,
        }
    }
}

/// Add the bytes `taken` to those already `held` of the same part.
fn add(held: &mut Option<OwnedSemaphorePermit>, taken: OwnedSemaphorePermit) {
    match held {
        Some(held) => held.merge(taken),
        None => *held = Some(taken),
    }
}

#[cfg(test)]
mod tests {
    use crate::response_budget::{ResponseBudget, ResponseBudgetSpent, SMALL_ANSWER};

    #[test]
    fn answers_hold_up_to_the_budget_and_no_byte_more() {
        let budget = ResponseBudget::new(100, 100);
        let mut first = budget.holding();
        let mut second = budget.holding();
        pretty_assertions::assert_eq!(first.take(60, 60), Ok(()));
        pretty_assertions::assert_eq!(second.take(40, 40), Ok(()));
        pretty_assertions::assert_eq!(second.take(1, 41), Err(ResponseBudgetSpent { capacity: 100 }));
        pretty_assertions::assert_eq!(budget.available(), 0);
    }

    #[test]
    fn a_dropped_answer_gives_its_bytes_back_whether_it_arrived_or_not() {
        let budget = ResponseBudget::new(100, 100);
        let mut arriving = budget.holding();
        arriving.take(30, 30).expect("room for the first bytes");
        arriving.take(20, 50).expect("room for the next");
        let arrived = arriving.into_held();
        pretty_assertions::assert_eq!(budget.available(), 50);
        let mut broken_off = budget.holding();
        broken_off.take(50, 50).expect("room for the rest");
        drop(broken_off);
        pretty_assertions::assert_eq!(budget.available(), 50);
        drop(arrived);
        pretty_assertions::assert_eq!(budget.available(), 100);
    }

    /// An eighth is kept for small answers, so large ones that fill the rest
    /// leave the short answer to a write its room.
    #[test]
    fn large_answers_leave_the_kept_part_to_small_ones() {
        let capacity = 16 * SMALL_ANSWER;
        let budget = ResponseBudget::new(capacity, SMALL_ANSWER);
        let mut large = budget.holding();
        large.take(14 * SMALL_ANSWER, 14 * SMALL_ANSWER).expect("room for the large answer");
        pretty_assertions::assert_eq!(large.take(1, 14 * SMALL_ANSWER + 1), Err(ResponseBudgetSpent { capacity }));
        let mut small = budget.holding();
        pretty_assertions::assert_eq!(small.take(SMALL_ANSWER, SMALL_ANSWER), Ok(()));
        pretty_assertions::assert_eq!(small.take(1, SMALL_ANSWER + 1), Err(ResponseBudgetSpent { capacity }));
        pretty_assertions::assert_eq!(budget.available(), SMALL_ANSWER);
    }

    /// One acquisition takes less than 4 GiB, and an answer may be allowed more.
    #[test]
    fn an_answer_of_more_than_4_gib_fits_a_budget_that_has_the_room() {
        let large = 5 << 30;
        let budget = ResponseBudget::new(6 << 30, large);
        let mut held = budget.holding();
        pretty_assertions::assert_eq!(held.take(large, large), Ok(()));
        pretty_assertions::assert_eq!(budget.available(), 1 << 30);
        assert!(budget.holding().take(large, large).is_err());
        pretty_assertions::assert_eq!(budget.available(), 1 << 30);
        drop(held);
        pretty_assertions::assert_eq!(budget.available(), 6 << 30);
    }

    /// The largest answer always fits an empty budget, so a budget of its size
    /// keeps nothing for small ones.
    #[test]
    fn the_largest_answer_fits_an_empty_budget() {
        for capacity in [1_000, 1_100, 8_000] {
            let budget = ResponseBudget::new(capacity, 1_000);
            pretty_assertions::assert_eq!(budget.holding().take(1_000, SMALL_ANSWER + 1), Ok(()), "{capacity}");
        }
    }
}
