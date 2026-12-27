//! Reading the body of an answer no further than the broker holds of one.
//!
//! `reqwest` reads a body whole, whatever its size, and a peer decides what it
//! sends. So a body is read piece by piece: one that announces more than the
//! limit is refused before any of it is read, and one that passes the limit, or
//! the room the budget has left, is refused at the piece that does. The rest is
//! never read, and the connection it was arriving on is closed.

use crate::response_budget::{HeldAnswer, HeldBytes, ResponseBudget, ResponseBudgetSpent};
use bytes::{Bytes, BytesMut};
use derive_more::{Deref, Eq as DeriveEq, PartialEq as DerivePartialEq};
use reqwest::Response;
use std::sync::Arc;
use thiserror::Error;

/// The most memory made ready for a body before any of it arrives, whatever
/// length it announces.
const READY_AT_ONCE: usize = 64 * 1024;

/// The body of an answer, counted against the budget it was read under until its
/// last holder drops it.
#[derive(Clone, Debug, Default, Deref, DeriveEq, DerivePartialEq)]
pub struct ResponseBody {
    /// The bytes.
    #[deref(forward)]
    bytes: Bytes,
    /// The room one reader of them takes in a budget.
    #[eq(skip)]
    #[partial_eq(skip)]
    room: usize,
    /// What they hold of the budget; `None` for bytes no budget counts.
    #[eq(skip)]
    #[partial_eq(skip)]
    held: Option<Arc<HeldAnswer>>,
}

impl From<Bytes> for ResponseBody {
    /// A body no budget counts.
    fn from(bytes: Bytes) -> ResponseBody {
        ResponseBody {
            room: bytes.len(),
            bytes,
            held: None,
        }
    }
}

/// The room a body takes in the budget, kept for what was made of its text and is
/// held in its place.
#[derive(Clone, Debug, Default)]
pub struct ResponseHold {
    /// What the body holds of the budget; `None` for one no budget counts.
    _held: Option<Arc<HeldAnswer>>,
}

impl ResponseBody {
    /// The room the body takes in the budget, given back once this and every
    /// other holder is dropped.
    #[must_use]
    pub fn hold(&self) -> ResponseHold {
        ResponseHold { _held: self.held.clone() }
    }

    /// The body for one more reader, which copies what it reads of it: its room is
    /// taken from `budget` once more.
    ///
    /// # Errors
    ///
    /// Returns [`ResponseBudgetSpent`] when the budget has no such room.
    pub fn held_again(&self, budget: &ResponseBudget) -> Result<ResponseBody, ResponseBudgetSpent> {
        let mut held = budget.holding();
        held.take(self.room, self.bytes.len())?;
        Ok(ResponseBody {
            bytes: self.bytes.clone(),
            room: self.room,
            held: Some(Arc::new(held.into_held())),
        })
    }

    /// The same bytes in memory of their own, which no budget counts, for a
    /// holder that keeps them past the exchange and bounds what it keeps itself.
    #[must_use]
    pub fn detached(&self) -> ResponseBody {
        ResponseBody {
            bytes: Bytes::copy_from_slice(&self.bytes),
            room: self.room,
            held: None,
        }
    }
}

/// A body that arrived, its bytes counted against the budget.
#[derive(Debug)]
pub struct ArrivedBody<'b> {
    /// The bytes.
    bytes: Bytes,
    /// What they hold of the budget.
    held: HeldBytes<'b>,
}

impl ArrivedBody<'_> {
    /// The bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The body, taking `room` bytes of the budget where what is made of it costs
    /// more than its own bytes do.
    ///
    /// # Errors
    ///
    /// Returns [`ResponseBudgetSpent`] when the budget has no such room.
    pub fn taking(mut self, room: usize) -> Result<ResponseBody, ResponseBudgetSpent> {
        let room = room.max(self.bytes.len());
        self.held.take(room - self.bytes.len(), self.bytes.len())?;
        Ok(ResponseBody {
            bytes: self.bytes,
            room,
            held: Some(Arc::new(self.held.into_held())),
        })
    }
}

/// Why the body of an answer was not read to its end.
#[derive(Debug, Error)]
pub enum ResponseBodyError {
    /// The body is larger than one may be.
    #[error("the body is larger than {limit} bytes")]
    TooLarge {
        /// The most bytes one body may hold.
        limit: usize,
    },
    /// The budget has no room for the rest of it.
    #[error(transparent)]
    NoRoom(#[from] ResponseBudgetSpent),
    /// The connection failed, or the time for the answer ran out.
    #[error(transparent)]
    Broken(#[from] reqwest::Error),
}

/// Read the body of `response`, at most `limit` bytes of it, counting it against
/// `budget`.
///
/// # Errors
///
/// Returns [`ResponseBodyError::TooLarge`] for a body of more than `limit` bytes,
/// [`ResponseBodyError::NoRoom`] once the budget has no room for the next piece,
/// and [`ResponseBodyError::Broken`] when the body does not arrive in full.
pub async fn read_body(mut response: Response, limit: usize, budget: &ResponseBudget) -> Result<ArrivedBody<'_>, ResponseBodyError> {
    // A length past the address width is past every limit.
    let announced = response.content_length().map(|length| usize::try_from(length).unwrap_or(usize::MAX));
    if announced.is_some_and(|length| length > limit) {
        return Err(ResponseBodyError::TooLarge { limit });
    }
    let mut held = budget.holding();
    let mut body = BytesMut::with_capacity(announced.unwrap_or_default().min(READY_AT_ONCE));
    while let Some(piece) = response.chunk().await? {
        let total = body.len().saturating_add(piece.len());
        if total > limit {
            return Err(ResponseBodyError::TooLarge { limit });
        }
        held.take(piece.len(), total)?;
        body.extend_from_slice(&piece);
    }
    Ok(ArrivedBody { bytes: body.freeze(), held })
}

#[cfg(test)]
mod tests {
    use crate::{
        response_body::{ResponseBody, ResponseBodyError, read_body},
        response_budget::ResponseBudget,
    };
    use bytes::Bytes;
    use reqwest::{Client, Response};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{sleep, timeout},
    };

    /// How an origin frames the body it answers with.
    #[derive(Clone, Copy, Debug)]
    enum Framing {
        /// Announced by `Content-Length`.
        Announced,
        /// In chunks, its length unsaid.
        Chunked,
    }

    /// The bytes one chunk of a chunked body carries.
    const CHUNK: usize = 1024;

    /// The answer of an origin that sends `length` bytes framed as `framing`,
    /// with the count of the body bytes it got rid of.
    async fn answer(length: usize, framing: Framing) -> (Response, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let written = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&written);
        tokio::spawn(async move {
            let (mut stream, _peer) = listener.accept().await.expect("a connection");
            let mut request = [0_u8; 1024];
            let _read = stream.read(&mut request).await;
            let head = match framing {
                Framing::Announced => format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"),
                Framing::Chunked => "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_owned(),
            };
            if stream.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let mut left = length;
            while left > 0 {
                let size = left.min(CHUNK);
                let data = vec![b'x'; size];
                let piece = match framing {
                    Framing::Announced => data,
                    Framing::Chunked => [format!("{size:x}\r\n").into_bytes(), data, b"\r\n".to_vec()].concat(),
                };
                if stream.write_all(&piece).await.is_err() {
                    return;
                }
                counted.fetch_add(size, Ordering::SeqCst);
                left -= size;
            }
            if matches!(framing, Framing::Chunked) {
                let _ended = stream.write_all(b"0\r\n\r\n").await;
            }
        });
        let client = Client::builder().timeout(Duration::from_secs(5)).build().expect("a buildable client");
        let response = client.get(format!("http://{address}/")).send().await.expect("the origin answers");
        (response, written)
    }

    /// The body of `response`, taking the room of its bytes.
    async fn read(response: Response, limit: usize, budget: &ResponseBudget) -> ResponseBody {
        let arrived = read_body(response, limit, budget).await.expect("a body within the limit and the budget");
        arrived.taking(0).expect("no more room than its bytes take")
    }

    #[tokio::test]
    async fn a_body_of_the_limit_is_read_and_one_byte_more_is_refused() {
        let budget = ResponseBudget::new(1 << 20, 4_096);
        for framing in [Framing::Announced, Framing::Chunked] {
            let (response, _written) = answer(4_096, framing).await;
            let body = read(response, 4_096, &budget).await;
            pretty_assertions::assert_eq!(body.len(), 4_096, "{framing:?}");
            drop(body);
            let (response, _written) = answer(4_097, framing).await;
            let refused = read_body(response, 4_096, &budget).await;
            assert!(matches!(refused, Err(ResponseBodyError::TooLarge { limit: 4_096 })), "{framing:?}: {refused:?}");
            pretty_assertions::assert_eq!(budget.available(), 1 << 20, "{framing:?}");
        }
    }

    /// A body whose length is unsaid is read no further than the limit, so the
    /// origin gets rid of no more of it than the sockets between them hold.
    #[tokio::test]
    async fn a_body_past_the_limit_is_read_no_further() {
        let length = 256 << 20;
        let (response, written) = answer(length, Framing::Chunked).await;
        let budget = ResponseBudget::new(1 << 20, 1 << 16);
        let refused = read_body(response, 1 << 16, &budget).await;
        assert!(matches!(refused, Err(ResponseBodyError::TooLarge { .. })), "{refused:?}");
        sleep(Duration::from_millis(50)).await;
        let sent = written.load(Ordering::SeqCst);
        assert!(sent < length / 4, "the origin sent {sent} bytes");
    }

    #[tokio::test]
    async fn a_body_the_budget_has_no_room_for_is_refused_and_one_after_it_is_read() {
        let budget = ResponseBudget::new(6_000, 6_000);
        let (response, _written) = answer(4_000, Framing::Announced).await;
        let first = read(response, 6_000, &budget).await;
        let (response, _written) = answer(4_000, Framing::Announced).await;
        let refused = read_body(response, 6_000, &budget).await;
        assert!(matches!(refused, Err(ResponseBodyError::NoRoom(_))), "{refused:?}");
        let (shared, hold) = (first.clone(), first.hold());
        drop(first);
        pretty_assertions::assert_eq!(budget.available(), 2_000, "another holder still reads the body");
        drop(shared);
        pretty_assertions::assert_eq!(budget.available(), 2_000, "what was made of the body is still held");
        drop(hold);
        let (response, _written) = answer(4_000, Framing::Announced).await;
        assert!(read_body(response, 6_000, &budget).await.is_ok());
    }

    #[tokio::test]
    async fn a_body_held_again_takes_its_room_for_each_reader() {
        let budget = ResponseBudget::new(2_500, 2_500);
        let (response, _written) = answer(1_000, Framing::Announced).await;
        let body = read(response, 2_500, &budget).await;
        let reader = body.held_again(&budget).expect("room for one reader");
        pretty_assertions::assert_eq!(reader, body);
        pretty_assertions::assert_eq!(budget.available(), 500);
        assert!(body.held_again(&budget).is_err());
        drop(body);
        pretty_assertions::assert_eq!(budget.available(), 1_500);
    }

    #[tokio::test]
    async fn a_detached_body_holds_the_same_bytes_and_none_of_the_budget() {
        let budget = ResponseBudget::new(6_000, 6_000);
        let (response, _written) = answer(1_000, Framing::Announced).await;
        let body = read(response, 6_000, &budget).await;
        let kept = body.detached();
        pretty_assertions::assert_eq!(kept, body);
        drop(body);
        pretty_assertions::assert_eq!(budget.available(), 6_000);
        pretty_assertions::assert_eq!(kept, ResponseBody::from(Bytes::from(vec![b'x'; 1_000])));
    }

    /// A text costs more once it is read than its bytes do, so its reader may ask
    /// for more room, for itself and for each that reads it too.
    #[tokio::test]
    async fn a_body_takes_the_room_its_reader_asks_for() {
        let budget = ResponseBudget::new(6_000, 6_000);
        let arrived = async || {
            let (response, _written) = answer(1_000, Framing::Announced).await;
            read_body(response, 6_000, &budget).await.expect("a body")
        };
        let least = arrived().await.taking(10).expect("room for its bytes");
        pretty_assertions::assert_eq!(budget.available(), 5_000);
        drop(least);
        let body = arrived().await.taking(2_500).expect("the room asked for");
        pretty_assertions::assert_eq!(budget.available(), 3_500);
        let again = body.detached().held_again(&budget).expect("the same room once more");
        pretty_assertions::assert_eq!(budget.available(), 1_000);
        assert!(arrived().await.taking(1_001).is_err());
        pretty_assertions::assert_eq!(budget.available(), 1_000);
        drop((body, again));
        pretty_assertions::assert_eq!(budget.available(), 6_000);
    }

    /// The client may leave while an answer is arriving, and the request with it.
    #[tokio::test]
    async fn a_reading_given_up_half_way_gives_its_room_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            let (mut stream, _peer) = listener.accept().await.expect("a connection");
            let mut request = [0_u8; 1024];
            let _read = stream.read(&mut request).await;
            let half = [b"HTTP/1.1 200 OK\r\nContent-Length: 2000\r\n\r\n".as_slice(), [b'x'; 1_000].as_slice()].concat();
            let _sent = stream.write_all(&half).await;
            sleep(Duration::from_secs(5)).await;
        });
        let response = Client::new().get(format!("http://{address}/")).send().await.expect("the origin answers");
        let budget = ResponseBudget::new(6_000, 6_000);
        let mut reading = Box::pin(read_body(response, 6_000, &budget));
        while budget.available() > 5_000 {
            assert!(timeout(Duration::from_millis(5), &mut reading).await.is_err(), "half of the body never arrives");
        }
        drop(reading);
        pretty_assertions::assert_eq!(budget.available(), 6_000);
    }
}
