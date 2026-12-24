//! The answers a test's context source gives in turn, and the answers a
//! source gives that the tests script more than once.

use sonic_rs::json;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use wiremock::{Request, Respond, ResponseTemplate};

/// Answers each request with the next answer it holds, and every request past
/// them with its last one.
pub(crate) struct InTurn {
    /// The answers not given yet, in order.
    answers: Mutex<VecDeque<ResponseTemplate>>,
    /// The answer once the others are given.
    last: ResponseTemplate,
}

impl InTurn {
    /// `first` answered once, then `last` to every request after it.
    pub(crate) fn new(first: ResponseTemplate, last: ResponseTemplate) -> InTurn {
        InTurn::of([first], last)
    }

    /// Each of `answers` in turn, then `last` to every request after them.
    pub(crate) fn of(answers: impl IntoIterator<Item = ResponseTemplate>, last: ResponseTemplate) -> InTurn {
        InTurn {
            answers: Mutex::new(answers.into_iter().collect()),
            last,
        }
    }

    /// `statuses` in turn, the last of them to every request after that.
    pub(crate) fn of_statuses(statuses: &[u16]) -> InTurn {
        let (last, first) = statuses.split_last().expect("a status to answer");
        InTurn::of(first.iter().copied().map(ResponseTemplate::new), ResponseTemplate::new(*last))
    }
}

impl Respond for InTurn {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.answers
            .lock()
            .expect("the answers are never poisoned")
            .pop_front()
            .unwrap_or_else(|| self.last.clone())
    }
}

/// Answers each request with the answer it was last switched to.
#[derive(Clone)]
pub(crate) struct Switched {
    /// The answer given now, shared by every clone.
    current: Arc<Mutex<ResponseTemplate>>,
}

impl Switched {
    /// `answer` until it is switched.
    pub(crate) fn to(answer: ResponseTemplate) -> Switched {
        Switched {
            current: Arc::new(Mutex::new(answer)),
        }
    }

    /// Answer every request after this with `answer`.
    pub(crate) fn switch(&self, answer: ResponseTemplate) {
        *self.current.lock().expect("the answer is never poisoned") = answer;
    }
}

impl Respond for Switched {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.current.lock().expect("the answer is never poisoned").clone()
    }
}

/// Answers 404 to every request about the subscription `missing`, and 204 to any
/// other.
pub(crate) struct HoldingAllBut {
    /// The identifier of the subscription the source does not hold.
    pub(crate) missing: &'static str,
}

impl Respond for HoldingAllBut {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        ResponseTemplate::new(if request.url.path().ends_with(self.missing) { 404 } else { 204 })
    }
}

/// Answers each request with `answer`, once it ran `while_answering`: what
/// happens elsewhere while the request is in flight.
pub(crate) struct Meanwhile<F> {
    /// What happens before the answer.
    pub(crate) while_answering: F,
    /// The answer.
    pub(crate) answer: ResponseTemplate,
}

impl<F: Fn() + Send + Sync> Respond for Meanwhile<F> {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        (self.while_answering)();
        self.answer.clone()
    }
}

/// An acceptance that comes two seconds late, past the forwarding timeout a
/// test gives its registration, so the placement gets no answer in time while
/// the source may hold the copy.
pub(crate) fn late_acceptance() -> ResponseTemplate {
    ResponseTemplate::new(201).set_delay(Duration::from_secs(2))
}

/// The answer of a source asked to create a subscription it already holds
/// (`AlreadyExists`, clause 5.5.2).
pub(crate) fn already_exists() -> ResponseTemplate {
    ResponseTemplate::new(409).set_body_json(json!({
        "type": "https://uri.etsi.org/ngsi-ld/errors/AlreadyExists",
        "title": "Already exists",
        "detail": "a subscription with this id already exists"
    }))
}
