//! The room the answers of one operation take in the budget of answers.
//!
//! The text of an answer is gone once its entities are in the model, but the model
//! holds on to them, and one operation may read answer after answer: a history
//! resumed window by window, Linked Entities level by level. Were the room of each
//! given back once it is read, the budget would bound every answer and not what
//! the operation holds of them all. So the room of an answer read within an
//! operation stays taken until the operation ends.
//!
//! The answers held are task-local rather than passed on beside the entities,
//! because the entities of several answers are merged into one on the way through
//! layers that share no signature. An operation is a request of a client, the
//! evaluation of one change for the Subscriptions it concerns, or one pass of a
//! Snapshot's capture. An answer read outside of any gives its room back once it is
//! read.

use andromeda_outbound_http::response_body::ResponseHold;
use std::cell::RefCell;
use tokio::task::futures::TaskLocalFuture;

tokio::task_local! {
    /// The answers the current operation has read.
    static ANSWERS_HELD: AnswersHeld;
}

/// The room of every answer one operation has read.
#[derive(Debug, Default)]
pub struct AnswersHeld(
    /// The answers, in the order they were read.
    RefCell<Vec<ResponseHold>>,
);

/// `operation`, the answers of context sources it reads held against the budget of
/// answers until it ends or is dropped.
pub fn holding_answers<F: Future>(operation: F) -> TaskLocalFuture<AnswersHeld, F> {
    ANSWERS_HELD.scope(AnswersHeld::default(), operation)
}

/// Hold `answers`, whose entities are in the model now, until the current operation
/// ends. Outside of any their room is given back here.
pub(crate) fn hold_on(answers: impl IntoIterator<Item = ResponseHold>) {
    ANSWERS_HELD.try_with(|AnswersHeld(held)| held.borrow_mut().extend(answers)).unwrap_or_default();
}

/// Whether the current task runs within an operation, for the test of a boundary
/// that opens one.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn is_within_operation() -> bool {
    ANSWERS_HELD.try_with(|_held| ()).is_ok()
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_limits::{AnswerContent, AnswerLimits},
        operation_answers::{hold_on, holding_answers, is_within_operation},
    };
    use andromeda_configuration::{
        human_byte_size::HumanByteSize,
        schema::{federation::forwarding::ForwardingConfig, request_limits::RequestLimitsConfig},
    };
    use pretty_assertions::assert_eq;
    use std::future::pending;
    use tokio::time::{Duration, timeout};

    fn limits() -> AnswerLimits {
        let forwarding = ForwardingConfig {
            max_answer_body: HumanByteSize::b(1_000),
            max_answers_in_flight: HumanByteSize::b(1_000),
            ..ForwardingConfig::default()
        };
        AnswerLimits::configured(&forwarding, &RequestLimitsConfig::default()).expect("sizes the platform addresses")
    }

    /// Whether `limits` have room for an answer of 600 bytes, whose room is handed
    /// over to the current operation.
    async fn reads_another(limits: &AnswerLimits) -> bool {
        let response = http::Response::new("x".repeat(600)).into();
        let answer = limits.read(response, AnswerContent::Data).await.expect("a body in memory arrives");
        answer.map(|body| hold_on([body.hold()])).is_ok()
    }

    #[tokio::test]
    async fn an_operation_holds_the_room_of_every_answer_until_it_ends() {
        let limits = limits();
        let read = holding_answers(async { [reads_another(&limits).await, reads_another(&limits).await] }).await;
        assert_eq!(read, [true, false]);
        assert!(holding_answers(reads_another(&limits)).await);
    }

    #[tokio::test]
    async fn an_operation_given_up_gives_the_room_back() {
        let limits = limits();
        let operation = holding_answers(async {
            assert!(reads_another(&limits).await);
            assert!(!reads_another(&limits).await);
            pending::<()>().await;
        });
        assert!(timeout(Duration::from_millis(20), operation).await.is_err());
        assert!(holding_answers(reads_another(&limits)).await);
    }

    #[tokio::test]
    async fn an_operation_is_the_one_around_the_task_alone() {
        assert!(holding_answers(async { is_within_operation() }).await);
        assert!(!is_within_operation());
    }

    #[tokio::test]
    async fn outside_of_an_operation_the_room_is_given_back_once_the_answer_is_read() {
        let limits = limits();
        assert!(reads_another(&limits).await);
        assert!(reads_another(&limits).await);
    }
}
