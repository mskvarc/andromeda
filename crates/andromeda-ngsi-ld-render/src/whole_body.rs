//! A body that is one value, serialised into its writer.
//!
//! A body is first serialised into one buffer and handed to the writer in one
//! piece: the serialiser then writes each token straight into memory, which
//! costs far less per token than handing every token to the writer. Holding
//! the body whole beside the writer's copy is only acceptable while the body is
//! small, so the buffer is held to a budget. A body that passes it (a geometry
//! of many positions, a large JSON value) is dropped from the buffer and
//! serialised again, each token handed to the writer as it is finished. The
//! buffer holds at most six times the budget, which only a body of escaped
//! control characters reaches, so a rendering holds a few MiB at most whatever
//! the size of its body.

use crate::{
    budget_formatter::BudgetFormatter,
    error::{RenderError, RenderedShape},
};
use serde::Serialize;
use sonic_rs::{Serializer, writer::BufferedWriter};
use std::io::{Error as IoError, Write};

/// The bytes, as [`BudgetFormatter`] counts them, a body may take in the
/// buffer before it is streamed instead. Only a body far larger than an
/// ordinary entity passes it, so the bodies that pay for a second
/// serialisation and the slower streaming are rare.
const BUFFERED_BODY_BUDGET: usize = 1024 * 1024;

/// The capacity the buffer starts with: an entity of a few dozen short
/// attributes fits it without growing it.
const INITIAL_BUFFER_CAPACITY: usize = 8 * 1024;

/// What serialising a body into the buffer came to.
enum Buffered {
    /// The whole body.
    Whole(Vec<u8>),
    /// The body passed the budget; nothing of it was kept.
    PastBudget,
}

/// Serialise `body` into `writer`.
///
/// # Errors
///
/// Returns [`RenderError::Serialization`] under `shape` when `body` cannot be
/// serialised and [`RenderError::Write`] when `writer` refuses its bytes.
pub(crate) fn write_whole_body<W: Write, T: Serialize + ?Sized>(writer: W, body: &T, shape: RenderedShape) -> Result<(), RenderError> {
    write_within(writer, body, shape, BUFFERED_BODY_BUDGET)
}

/// Serialise `body` into `writer`, buffered while it takes at most `budget`
/// bytes and streamed past that.
///
/// # Errors
///
/// As [`write_whole_body`].
fn write_within<W: Write, T: Serialize + ?Sized>(mut writer: W, body: &T, shape: RenderedShape, budget: usize) -> Result<(), RenderError> {
    match buffered(body, budget).map_err(|source| RenderError::serialization(shape, source))? {
        Buffered::Whole(bytes) => writer.write_all(&bytes).map_err(|source| RenderError::write(shape, source)),
        Buffered::PastBudget => sonic_rs::to_writer(BufferedWriter::new(writer), body).map_err(|source| streaming_failure(shape, source)),
    }
}

/// What a streamed serialisation's failure `source` is under `shape`. The
/// compact spelling never fails a write itself, so an I/O failure is the
/// writer's.
fn streaming_failure(shape: RenderedShape, source: sonic_rs::Error) -> RenderError {
    if source.is_io() {
        RenderError::write(shape, IoError::from(source))
    } else {
        RenderError::serialization(shape, source)
    }
}

/// Serialise `body` into a buffer held to `budget` bytes.
///
/// A buffer never fails a write, so the only I/O failure the serialiser can
/// report here is the formatter's refusal of the budget.
///
/// # Errors
///
/// Returns the serialiser's error when `body` cannot be serialised.
fn buffered<T: Serialize + ?Sized>(body: &T, budget: usize) -> Result<Buffered, sonic_rs::Error> {
    let mut buffer = Vec::with_capacity(INITIAL_BUFFER_CAPACITY.min(budget));
    match body.serialize(&mut Serializer::with_formatter(&mut buffer, BudgetFormatter::new(budget))) {
        Ok(()) => Ok(Buffered::Whole(buffer)),
        Err(refusal) if refusal.is_io() => Ok(Buffered::PastBudget),
        Err(refusal) => Err(refusal),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::{RenderError, RenderedShape},
        whole_body::write_within,
    };
    use serde::Serialize;
    use std::{
        collections::BTreeMap,
        io::{Error as IoError, ErrorKind, Result as IoResult, Write},
    };

    /// A sink that takes every write in pieces of at most `piece` bytes and
    /// records how many writes it took.
    struct RecordingSink {
        bytes: Vec<u8>,
        writes: usize,
        piece: usize,
    }

    impl RecordingSink {
        fn new(piece: usize) -> RecordingSink {
            RecordingSink {
                bytes: Vec::new(),
                writes: 0,
                piece,
            }
        }
    }

    impl Write for RecordingSink {
        fn write(&mut self, buffer: &[u8]) -> IoResult<usize> {
            let taken = buffer.len().min(self.piece);
            self.bytes.extend_from_slice(&buffer[..taken]);
            self.writes += 1;
            Ok(taken)
        }

        fn flush(&mut self) -> IoResult<()> {
            Ok(())
        }
    }

    /// A sink that refuses every write.
    struct RefusingSink;

    impl Write for RefusingSink {
        fn write(&mut self, _buffer: &[u8]) -> IoResult<usize> {
            Err(IoError::from(ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> IoResult<()> {
            Ok(())
        }
    }

    /// A body of many short strings, numbers and nested values.
    #[derive(Serialize)]
    struct Body {
        id: &'static str,
        values: Vec<(u32, f64, &'static str)>,
    }

    fn body() -> Body {
        Body {
            id: "urn:ngsi-ld:Room:1",
            values: (0..200).map(|index| (index, f64::from(index) / 8.0, "text \"quoted\" é")).collect(),
        }
    }

    #[test]
    fn a_body_within_the_budget_reaches_the_writer_in_one_write_as_the_serialiser_spells_it() {
        let body = body();
        let mut sink = RecordingSink::new(usize::MAX);
        write_within(&mut sink, &body, RenderedShape::Entity, usize::MAX).expect("the body is written");
        pretty_assertions::assert_eq!(sink.bytes, sonic_rs::to_vec(&body).expect("the serialiser's spelling"));
        pretty_assertions::assert_eq!(sink.writes, 1);
    }

    #[test]
    fn a_body_past_the_budget_is_streamed_as_the_serialiser_spells_it() {
        let body = body();
        let mut sink = RecordingSink::new(usize::MAX);
        write_within(&mut sink, &body, RenderedShape::Entity, 64).expect("the body is written");
        pretty_assertions::assert_eq!(sink.bytes, sonic_rs::to_vec(&body).expect("the serialiser's spelling"));
        assert!(
            sink.writes > 200,
            "a streamed body reaches the writer token by token, not in {} writes",
            sink.writes
        );
    }

    #[test]
    fn a_writer_taking_short_writes_receives_the_whole_buffered_body() {
        let body = body();
        let mut sink = RecordingSink::new(7);
        write_within(&mut sink, &body, RenderedShape::Entity, usize::MAX).expect("the body is written");
        pretty_assertions::assert_eq!(sink.bytes, sonic_rs::to_vec(&body).expect("the serialiser's spelling"));
    }

    #[test]
    fn a_writer_refusing_a_buffered_or_a_streamed_body_is_a_write_failure() {
        for budget in [usize::MAX, 64] {
            let refused = write_within(RefusingSink, &body(), RenderedShape::Resource, budget);
            assert!(
                matches!(refused, Err(RenderError::Write { shape: RenderedShape::Resource, ref source }) if source.kind() == ErrorKind::BrokenPipe),
                "budget {budget}: {refused:?}"
            );
        }
    }

    #[test]
    fn a_body_the_serialiser_refuses_within_the_budget_is_a_serialisation_failure_with_nothing_written() {
        let unkeyable = BTreeMap::from([(vec![1_u8], 1_u8)]);
        let mut sink = RecordingSink::new(usize::MAX);
        let refused = write_within(&mut sink, &unkeyable, RenderedShape::TemporalEntity, usize::MAX);
        assert!(
            matches!(
                refused,
                Err(RenderError::Serialization {
                    shape: RenderedShape::TemporalEntity,
                    ..
                })
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(sink.bytes, Vec::<u8>::new());
    }

    /// The 100-character string passes the budget of 64 in the buffered
    /// pass, so the key the serialiser refuses is reached only while the body
    /// streams, after the string and the map's opening were written.
    #[test]
    fn a_body_the_serialiser_refuses_past_the_budget_is_a_serialisation_failure_after_what_was_streamed() {
        let text = "x".repeat(100);
        let body = (&text, BTreeMap::from([(vec![1_u8], 1_u8)]));
        let mut sink = RecordingSink::new(usize::MAX);
        let refused = write_within(&mut sink, &body, RenderedShape::TemporalEntity, 64);
        assert!(
            matches!(
                refused,
                Err(RenderError::Serialization {
                    shape: RenderedShape::TemporalEntity,
                    ..
                })
            ),
            "{refused:?}"
        );
        pretty_assertions::assert_eq!(String::from_utf8(sink.bytes).expect("UTF-8"), format!("[\"{text}\",{{"));
    }
}
