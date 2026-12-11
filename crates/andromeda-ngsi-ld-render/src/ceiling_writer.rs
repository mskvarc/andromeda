//! A body sink that counts the bytes it accepts and refuses the piece that
//! would take them past a limit.
//!
//! The count is kept here and nowhere else, so whatever writes a page (its
//! envelope, each member) is held to the one limit, and a refused piece leaves
//! nothing of itself in the body.

use std::io::{Error as IoError, Write};

/// Why the sink did not take a piece.
#[derive(Debug)]
pub(crate) enum CeilingRefusal {
    /// The piece would take the body to this many bytes, past the limit.
    Reached(usize),
    /// The sink under the count failed.
    Write(IoError),
}

/// A sink over `W` that accepts at most `limit` bytes.
#[derive(Debug)]
pub(crate) struct CeilingWriter<W> {
    /// The sink the accepted bytes go to.
    inner: W,
    /// The bytes accepted so far.
    accepted: usize,
    /// The most bytes the sink accepts.
    limit: usize,
    /// The bytes the body would have held with the first refused piece, once
    /// a piece was refused.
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

    /// The limit the sink holds its pieces to.
    pub(crate) const fn limit(&self) -> usize {
        self.limit
    }

    /// The sink, with every accepted byte.
    pub(crate) fn into_inner(self) -> W {
        self.inner
    }

    /// Admit `piece` whole into the sink, or refuse it whole. Once a piece was
    /// refused for the limit, every later piece is refused with the count the
    /// first refusal reached.
    pub(crate) fn admit(&mut self, piece: &[u8]) -> Result<(), CeilingRefusal> {
        if let Some(reached) = self.refused_at {
            return Err(CeilingRefusal::Reached(reached));
        }
        let reached = self.accepted.saturating_add(piece.len());
        if reached > self.limit {
            self.refused_at = Some(reached);
            return Err(CeilingRefusal::Reached(reached));
        }
        self.inner.write_all(piece).map_err(CeilingRefusal::Write)?;
        self.accepted = reached;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::ceiling_writer::{CeilingRefusal, CeilingWriter};

    #[test]
    fn a_page_exactly_at_the_ceiling_is_accepted() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        writer.admit(&[1; 60]).expect("60 bytes fit 100");
        writer.admit(&[2; 40]).expect("100 bytes fit 100");
        pretty_assertions::assert_eq!(writer.into_inner().len(), 100);
    }

    #[test]
    fn a_piece_past_the_ceiling_is_refused_unwritten() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        writer.admit(&[1; 60]).expect("60 bytes fit 100");
        assert!(matches!(writer.admit(&[2; 41]), Err(CeilingRefusal::Reached(101))));
        pretty_assertions::assert_eq!(writer.into_inner(), vec![1; 60]);
    }

    #[test]
    fn a_refused_writer_refuses_every_later_piece_with_the_first_count() {
        let mut writer = CeilingWriter::new(Vec::new(), 100);
        assert!(matches!(writer.admit(&[1; 101]), Err(CeilingRefusal::Reached(101))));
        assert!(matches!(writer.admit(&[2; 1]), Err(CeilingRefusal::Reached(101))));
        pretty_assertions::assert_eq!(writer.into_inner(), Vec::<u8>::new());
    }
}
