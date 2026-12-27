//! One answer of a Context Source, read by every registration whose request it
//! can't tell apart.
//!
//! Clause 5.7.3.4 forwards a retrieval to the "matching endpoints", and one
//! endpoint can stand behind many registrations, one for each Entity Type it
//! holds. Where nothing the source sees tells their requests apart, the request
//! is sent once and its answer handed to each registration, which reads it as
//! its own: under its own mode and its own timeout, with its own warnings, and
//! counted on its own health members and cooldown.
//!
//! The registrations walk the pages of an answer side by side. A page is kept
//! until each registration still walking has read it, so no more of an answer is
//! held than the slowest of them is behind.

use crate::{
    answer_limits::AnswerContent,
    forwarding_client::ForwardingClient,
    request_identity::RequestIdentity,
    source_exchange::{Exchanged, exchange},
};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use reqwest::Request;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// One exchange, awaited by every registration that reads its answer.
type SharedExchange = Shared<BoxFuture<'static, Exchanged>>;

/// An exchange some registration has still to read.
struct KeptExchange {
    /// The exchange.
    exchange: SharedExchange,
    /// The readers that have still to read it.
    unread: HashSet<usize>,
}

/// The registrations that are reading, and what is kept for them.
struct Reading {
    /// The readers that may still ask.
    readers: HashSet<usize>,
    /// The exchanges kept, by the request that was sent.
    kept: HashMap<RequestIdentity, KeptExchange>,
}

impl Reading {
    /// The exchange of the request `identity` for `reader`: the one another
    /// reader started, or the one `start` starts.
    ///
    /// A reader that asks the same request again is after a new answer.
    fn joined(&mut self, reader: usize, identity: RequestIdentity, start: impl FnOnce() -> SharedExchange) -> SharedExchange {
        match self.kept.entry(identity) {
            Entry::Occupied(mut kept) => {
                if !kept.get_mut().unread.remove(&reader) {
                    return start();
                }
                if kept.get().unread.is_empty() {
                    return kept.remove().exchange;
                }
                kept.get().exchange.clone()
            }
            Entry::Vacant(free) => {
                let exchange = start();
                let unread: HashSet<usize> = self.readers.iter().copied().filter(|other| *other != reader).collect();
                if !unread.is_empty() {
                    free.insert(KeptExchange {
                        exchange: exchange.clone(),
                        unread,
                    });
                }
                exchange
            }
        }
    }

    /// Keep nothing more for `reader`, which asks no further request.
    fn leave(&mut self, reader: usize) {
        self.readers.remove(&reader);
        self.kept.retain(|_, kept| {
            kept.unread.remove(&reader);
            !kept.unread.is_empty()
        });
    }
}

/// The answers a group of registrations reads together.
struct SharedAnswers {
    /// The longest timeout among the registrations, which every request of the
    /// group gets, so that one giving up earlier ends its own wait alone.
    longest_timeout: Duration,
    /// Who is reading, and what is kept.
    reading: Mutex<Reading>,
}

impl SharedAnswers {
    /// The readers and what is kept for them.
    fn reading(&self) -> MutexGuard<'_, Reading> {
        self.reading.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One registration's hold on the answers its group reads together, given up
/// when it is dropped.
pub(crate) struct AnswerReader {
    /// The answers of the group.
    answers: Arc<SharedAnswers>,
    /// Which of the readers of the group this is.
    reader: usize,
}

impl AnswerReader {
    /// A reader for each of `count` registrations, the longest of whose
    /// timeouts is `longest_timeout`.
    pub(crate) fn group(count: usize, longest_timeout: Duration) -> Vec<AnswerReader> {
        let answers = Arc::new(SharedAnswers {
            longest_timeout,
            reading: Mutex::new(Reading {
                readers: (0..count).collect(),
                kept: HashMap::new(),
            }),
        });
        (0..count)
            .map(|reader| AnswerReader {
                answers: Arc::clone(&answers),
                reader,
            })
            .collect()
    }

    /// How long a request of the group is waited for at most.
    pub(crate) fn longest_timeout(&self) -> Duration {
        self.answers.longest_timeout
    }

    /// The answer to `request`, sent through `client` unless another reader of
    /// the group has sent it.
    pub(crate) async fn answer_to(&self, client: &ForwardingClient, request: Request) -> Exchanged {
        let identity = RequestIdentity::of(&request);
        let start = || {
            let client = client.clone(); // clone: the exchange outlives the registration that started it
            async move { exchange(&client, request, AnswerContent::Data).await }.boxed().shared()
        };
        let joined = self.answers.reading().joined(self.reader, identity, start);
        joined.await
    }
}

impl Drop for AnswerReader {
    fn drop(&mut self) {
        self.answers.reading().leave(self.reader);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        request_identity::RequestIdentity,
        shared_answers::{Reading, SharedExchange},
        source_exchange::SentResponse,
    };
    use andromeda_outbound_http::response_body::ResponseBody;
    use futures::{FutureExt, future::ready};
    use pretty_assertions::assert_eq;
    use reqwest::{Client, StatusCode};
    use std::{cell::Cell, collections::HashMap};

    /// The request for page `number`.
    fn page(number: u32) -> RequestIdentity {
        let request = Client::new().get(format!("http://source/entities?offset={number}")).build();
        RequestIdentity::of(&request.expect("the request builds"))
    }

    /// An exchange the source has answered.
    fn answered() -> SharedExchange {
        let sent = SentResponse {
            status: StatusCode::OK,
            warning: None,
            ngsild_warnings: Vec::new(),
            returned_version: None,
            entity_map: None,
            next_page: None,
            partial_page: None,
            body: Ok(ResponseBody::default()),
        };
        ready(Ok(sent)).boxed().shared()
    }

    /// `count` registrations reading, nothing kept for them.
    fn reading(count: usize) -> Reading {
        Reading {
            readers: (0..count).collect(),
            kept: HashMap::new(),
        }
    }

    #[test]
    fn a_page_is_kept_until_every_reader_has_read_it() {
        let mut reading = reading(3);
        let sent = Cell::new(0);
        let start = || {
            sent.set(sent.get() + 1);
            answered()
        };
        for reader in 0..3 {
            assert_eq!(reading.kept.len(), usize::from(reader > 0), "before reader {reader}");
            drop(reading.joined(reader, page(1), start));
        }
        assert_eq!((sent.get(), reading.kept.len()), (1, 0));
    }

    /// A walk ends early for a registration that starts to cool down or runs out
    /// of time, and the pages after that are for the others alone.
    #[test]
    fn nothing_is_kept_for_a_reader_that_left() {
        let mut reading = reading(2);
        drop(reading.joined(0, page(1), answered));
        assert_eq!(reading.kept.len(), 1);
        reading.leave(1);
        assert_eq!(reading.kept.len(), 0);
        drop(reading.joined(0, page(2), answered));
        assert_eq!(reading.kept.len(), 0);
    }

    #[test]
    fn a_reader_asking_again_is_sent_a_new_request() {
        let mut reading = reading(2);
        let sent = Cell::new(0);
        let start = || {
            sent.set(sent.get() + 1);
            answered()
        };
        drop(reading.joined(0, page(1), start));
        drop(reading.joined(0, page(1), start));
        drop(reading.joined(1, page(1), start));
        assert_eq!((sent.get(), reading.kept.len()), (2, 0));
    }
}
