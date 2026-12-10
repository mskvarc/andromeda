//! A body sink that counts the bytes it accepts and refuses the write that
//! would take them past a limit.
//!
//! The count is kept here and nowhere else, so whatever writes a page (an
//! envelope, a member, the serialiser's string fragments) is held to the one
//! limit, and a refused write leaves nothing of itself in the body.

use std::io::{Error as IoError, Result as IoResult, Write};
use thiserror::Error;

/// The error a refused write returns to the serialiser driving it.
#[derive(Debug, Error)]
#[error("the write would take the body past its limit")]
struct LimitReached;

/// A sink over `W` that accepts at most `limit` bytes.
#[derive(Debug)]
pub(crate) struct CeilingWriter<W> {
    /// The sink the accepted bytes go to.
    inner: W,
    /// The bytes accepted so far.
    accepted: usize,
    /// The most bytes the sink accepts.
    limit: usize,
    /// The bytes the body would have held with the first refused write, once
    /// a write was refused.
    refused_at: Option<usize>,
}

impl<W: Write> CeilingWriter<W> {
    /// A sink over `inner` accepting at most `limit` bytes.
    pub(crate) const fn new(inner: W, limit: usize) -> CeilingWriter<W> {
        CeilingWriter {
            inner,
            accepted: 0,
            limit,
            refused_at: None,
        }
    }

    /// The bytes the body would have held with the first refused write, if a
    /// write was refused.
    pub(crate) const fn refused_at(&self) -> Option<usize> {
        self.refused_at
    }

    /// The limit the sink holds its writes to.
    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    /// The sink, with every accepted byte.
    pub(crate) fn into_inner(self) -> W {
        self.inner
    }

    /// Admit `buffer` whole into the sink, or refuse it whole.
    fn admit(&mut self, buffer: &[u8]) -> IoResult<()> {
        if self.refused_at.is_some() {
            return Err(IoError::other(LimitReached));
        }
        let reached = self.accepted.saturating_add(buffer.len());
        if reached > self.limit {
            self.refused_at = Some(reached);
            return Err(IoError::other(LimitReached));
        }
        self.inner.write_all(buffer)?;
        self.accepted = reached;
        Ok(())
    }
}

impl<W: Write> Write for CeilingWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> IoResult<usize> {
        self.admit(buffer)?;
        Ok(buffer.len())
    }

    fn write_all(&mut self, buffer: &[u8]) -> IoResult<()> {
        self.admit(buffer)
    }

    fn flush(&mut self) -> IoResult<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use crate::ceiling_writer::CeilingWriter;
    use std::io::Write;

    #[test]
    fn a_page_exactly_at_the_ceiling_is_accepted() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        writer.write_all(&[1; 60]).expect("60 bytes fit 100");
        writer.write_all(&[2; 40]).expect("100 bytes fit 100");
        pretty_assertions::assert_eq!(writer.refused_at(), None);
        pretty_assertions::assert_eq!(writer.into_inner().len(), 100);
    }

    #[test]
    fn a_write_past_the_ceiling_is_refused_unwritten() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        writer.write_all(&[1; 60]).expect("60 bytes fit 100");
        assert!(writer.write_all(&[2; 41]).is_err(), "101 bytes do not fit 100");
        pretty_assertions::assert_eq!(writer.refused_at(), Some(101));
        pretty_assertions::assert_eq!(writer.into_inner(), vec![1; 60]);
    }

    #[test]
    fn a_refused_writer_refuses_every_later_write() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        assert!(writer.write_all(&[1; 101]).is_err(), "101 bytes do not fit 100");
        assert!(writer.write_all(&[2; 1]).is_err(), "a refused page takes nothing more");
        pretty_assertions::assert_eq!(writer.refused_at(), Some(101));
        pretty_assertions::assert_eq!(writer.into_inner(), Vec::<u8>::new());
    }
}
