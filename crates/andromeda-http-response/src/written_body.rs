//! A response body written in fixed-size chunks.
//!
//! A typed entity response is serialised straight into the body. Writing it
//! into one growing buffer would hold, at the moment the buffer doubles, the
//! old and the new copy of everything written so far; chunks of a fixed size
//! hold the body once and one partly filled chunk beside it, whatever the size
//! of the entity. The chunks go to the wire as they are, with the body's exact
//! length announced.

use axum::body::{Body, Bytes, HttpBody};
use http_body::{Frame, SizeHint};
use std::{
    collections::VecDeque,
    convert::Infallible,
    io::{Result as IoResult, Write},
    mem::replace,
    pin::Pin,
    task::{Context, Poll},
};

/// The size of one chunk of a written body.
const CHUNK_SIZE: usize = 64 * 1024;

/// A body being written, chunk by chunk.
#[derive(Debug)]
pub(crate) struct WrittenBody {
    /// The chunks already filled.
    filled: VecDeque<Bytes>,
    /// The chunk being filled.
    current: Vec<u8>,
}

impl WrittenBody {
    /// An empty body.
    pub(crate) fn new() -> WrittenBody {
        WrittenBody {
            filled: VecDeque::new(),
            current: Vec::with_capacity(CHUNK_SIZE),
        }
    }

    /// The bytes written so far.
    pub(crate) fn len(&self) -> usize {
        self.filled.iter().map(Bytes::len).sum::<usize>() + self.current.len()
    }

    /// The body, ready to be sent.
    pub(crate) fn into_body(self) -> Body {
        let WrittenBody { mut filled, current } = self;
        if !current.is_empty() {
            filled.push_back(Bytes::from(current));
        }
        let length = filled.iter().map(Bytes::len).sum::<usize>();
        Body::new(WrittenChunks {
            chunks: filled,
            remaining: u64::try_from(length).ok(),
        })
    }
}

impl WrittenBody {
    /// Append `fragment` to the body.
    ///
    /// The serialiser hands over one fragment per token, most of a few bytes,
    /// so a fragment that fits the room left in the chunk being filled is
    /// copied in place, inlined into the serialiser; the chunk was created
    /// with its full size, so the copy never grows it.
    #[inline]
    fn append(&mut self, fragment: &[u8]) {
        if fragment.len() <= CHUNK_SIZE - self.current.len() {
            self.current.extend_from_slice(fragment);
        } else {
            self.append_across_chunks(fragment);
        }
    }

    /// Append `fragment`, which does not fit the room left in the chunk being
    /// filled: each chunk filled is set aside and the rest goes on in a new
    /// one, so every chunk but the last holds exactly [`CHUNK_SIZE`] bytes.
    #[cold]
    fn append_across_chunks(&mut self, fragment: &[u8]) {
        let mut rest = fragment;
        while !rest.is_empty() {
            if self.current.len() == CHUNK_SIZE {
                let full = replace(&mut self.current, Vec::with_capacity(CHUNK_SIZE));
                self.filled.push_back(Bytes::from(full));
            }
            let (taken, left) = rest.split_at(rest.len().min(CHUNK_SIZE - self.current.len()));
            self.current.extend_from_slice(taken);
            rest = left;
        }
    }
}

impl Write for WrittenBody {
    #[inline]
    fn write(&mut self, buffer: &[u8]) -> IoResult<usize> {
        self.append(buffer);
        Ok(buffer.len())
    }

    #[inline]
    fn write_all(&mut self, buffer: &[u8]) -> IoResult<()> {
        self.append(buffer);
        Ok(())
    }

    fn flush(&mut self) -> IoResult<()> {
        Ok(())
    }
}

/// The filled chunks of a written body, sent in order.
#[derive(Debug)]
struct WrittenChunks {
    /// The chunks not yet sent.
    chunks: VecDeque<Bytes>,
    /// The bytes not yet sent, when the length is representable.
    remaining: Option<u64>,
}

impl HttpBody for WrittenChunks {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let chunks = self.get_mut();
        let next = chunks.chunks.pop_front();
        if let Some(chunk) = &next {
            chunks.remaining = chunks
                .remaining
                .zip(u64::try_from(chunk.len()).ok())
                .map(|(remaining, sent)| remaining.saturating_sub(sent));
        }
        Poll::Ready(next.map(|chunk| Ok(Frame::data(chunk))))
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        self.remaining.map_or_else(SizeHint::default, SizeHint::with_exact)
    }
}

#[cfg(test)]
mod tests {
    use crate::written_body::{CHUNK_SIZE, WrittenBody};
    use axum::body::{Bytes, HttpBody, to_bytes};
    use std::io::Write;

    /// A body written in many pieces across several chunks reads back as
    /// what was written, and announces its exact length.
    #[tokio::test]
    async fn a_body_spanning_several_chunks_reads_back_whole_with_its_length() {
        let written: Vec<u8> = (0..(CHUNK_SIZE * 2 + 17)).map(|index| u8::try_from(index % 251).expect("below 251")).collect();
        let mut body = WrittenBody::new();
        for piece in written.chunks(1000) {
            body.write_all(piece).expect("an in-memory body accepts every write");
        }
        let body = body.into_body();
        pretty_assertions::assert_eq!(body.size_hint().exact(), u64::try_from(written.len()).ok());
        let read = to_bytes(body, usize::MAX).await.expect("the body reads");
        pretty_assertions::assert_eq!(read.as_ref(), written.as_slice());
    }

    /// The length counts the filled chunks and the one being filled.
    #[test]
    fn the_length_of_a_body_spanning_several_chunks_is_what_was_written() {
        let mut body = WrittenBody::new();
        body.write_all(&vec![7_u8; CHUNK_SIZE * 2 + 5]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(body.len(), CHUNK_SIZE * 2 + 5);
    }

    /// An empty body has nothing to send and says so.
    #[tokio::test]
    async fn an_empty_body_sends_nothing() {
        let body = WrittenBody::new().into_body();
        pretty_assertions::assert_eq!(body.size_hint().exact(), Some(0));
        let read = to_bytes(body, usize::MAX).await.expect("the body reads");
        assert!(read.is_empty());
    }

    /// The lengths of the filled chunks, then of the chunk being filled.
    fn chunk_lengths(body: &WrittenBody) -> Vec<usize> {
        body.filled.iter().map(Bytes::len).chain([body.current.len()]).collect()
    }

    #[test]
    fn a_fragment_that_exactly_fills_the_chunk_sets_nothing_aside_until_the_next_byte() {
        let mut body = WrittenBody::new();
        body.write_all(&vec![1; CHUNK_SIZE - 1]).expect("an in-memory body accepts every write");
        body.write_all(&[2]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE]);
        body.write_all(&[3]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE, 1]);
        pretty_assertions::assert_eq!(body.current, vec![3]);
    }

    #[test]
    fn a_fragment_one_byte_past_the_room_left_splits_across_two_chunks() {
        let mut body = WrittenBody::new();
        body.write_all(&vec![1; CHUNK_SIZE - 3]).expect("an in-memory body accepts every write");
        body.write_all(&[2, 3, 4, 5]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE, 1]);
        assert!(body.filled.front().is_some_and(|chunk| chunk.ends_with(&[1, 2, 3, 4])));
        pretty_assertions::assert_eq!(body.current, vec![5]);
    }

    #[test]
    fn a_fragment_longer_than_two_chunks_after_a_partial_chunk_fills_every_chunk_but_the_last() {
        let mut body = WrittenBody::new();
        body.write_all(&[1; 10]).expect("an in-memory body accepts every write");
        body.write_all(&vec![2; CHUNK_SIZE * 2 + 7]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE, CHUNK_SIZE, 17]);
    }

    #[test]
    fn an_empty_fragment_writes_nothing_and_sets_no_chunk_aside() {
        let mut body = WrittenBody::new();
        body.write_all(&vec![1; CHUNK_SIZE]).expect("an in-memory body accepts every write");
        pretty_assertions::assert_eq!(body.write(&[]).expect("an in-memory body accepts every write"), 0);
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE]);
    }

    #[test]
    fn a_write_takes_the_whole_fragment_whether_or_not_it_fits_the_chunk() {
        let mut body = WrittenBody::new();
        pretty_assertions::assert_eq!(body.write(&[1; 5]).expect("an in-memory body accepts every write"), 5);
        let spanning = vec![2; CHUNK_SIZE];
        pretty_assertions::assert_eq!(body.write(&spanning).expect("an in-memory body accepts every write"), CHUNK_SIZE);
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE, 5]);
    }

    #[test]
    fn small_fragments_fill_the_chunk_without_growing_it() {
        let mut body = WrittenBody::new();
        let capacity = body.current.capacity();
        for _ in 0..CHUNK_SIZE / 4 {
            body.write_all(b"\"a\":").expect("an in-memory body accepts every write");
        }
        pretty_assertions::assert_eq!(chunk_lengths(&body), vec![CHUNK_SIZE]);
        pretty_assertions::assert_eq!(body.current.capacity(), capacity);
    }
}
