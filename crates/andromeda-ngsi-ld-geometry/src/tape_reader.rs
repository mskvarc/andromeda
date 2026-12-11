//! Reading a recorded `coordinates` member back, one item at a time.
//!
//! The tape keeps array boundaries and members in one sequence and the
//! doubles of its ordinates in another; the reader walks both together, so a
//! nesting reader sees each item as the member it was written as.

use crate::coordinate_tape::CoordinateStep;
use std::slice::Iter;

/// One item read back from a [`CoordinateTape`](crate::coordinate_tape::CoordinateTape).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TapeItem {
    /// An array opens.
    Open,
    /// The innermost open array closes.
    Close,
    /// A number, as the double nearest to it.
    Ordinate(f64),
    /// A member that is neither an array nor a number a finite double stands
    /// for.
    Other,
}

/// Reads a [`CoordinateTape`](crate::coordinate_tape::CoordinateTape) back,
/// one item at a time.
#[derive(Debug)]
pub(crate) struct TapeReader<'t> {
    /// The steps not read yet.
    steps: Iter<'t, CoordinateStep>,
    /// The ordinates not read yet.
    ordinates: Iter<'t, f64>,
}

impl<'t> TapeReader<'t> {
    /// A reader of `steps`, whose ordinate steps stand for `ordinates` in
    /// order.
    pub(crate) const fn new(steps: Iter<'t, CoordinateStep>, ordinates: Iter<'t, f64>) -> TapeReader<'t> {
        TapeReader { steps, ordinates }
    }

    /// The next item, or `None` past the last one.
    ///
    /// Every recorded ordinate step has its double beside it; a step without
    /// one reads as a member that is no ordinate.
    pub(crate) fn next_item(&mut self) -> Option<TapeItem> {
        self.steps.next().map(|step| match step {
            CoordinateStep::Open => TapeItem::Open,
            CoordinateStep::Close => TapeItem::Close,
            CoordinateStep::Ordinate => self.ordinates.next().map_or(TapeItem::Other, |ordinate| TapeItem::Ordinate(*ordinate)),
            CoordinateStep::Other => TapeItem::Other,
        })
    }

    /// Whether the next item closes the innermost open array, consuming it if
    /// it does.
    ///
    /// The end of the tape closes every array still open.
    pub(crate) fn closes(&mut self) -> bool {
        match self.steps.as_slice().first() {
            Some(CoordinateStep::Close) => {
                self.steps.next();
                true
            }
            Some(CoordinateStep::Open | CoordinateStep::Ordinate | CoordinateStep::Other) => false,
            None => true,
        }
    }

    /// How many members the innermost open array holds from here to its
    /// close, or to the end of the tape, without consuming any.
    ///
    /// A reader sizes what it builds from this count, so a list of a million
    /// positions is allocated once instead of regrown by doubling.
    pub(crate) fn members(&self) -> usize {
        self.steps
            .as_slice()
            .iter()
            .scan(0_usize, |depth, step| match step {
                CoordinateStep::Open => {
                    let starts = *depth == 0;
                    *depth += 1;
                    Some(starts)
                }
                CoordinateStep::Close => depth.checked_sub(1).map(|outer| {
                    *depth = outer;
                    false
                }),
                CoordinateStep::Ordinate | CoordinateStep::Other => Some(*depth == 0),
            })
            .filter(|starts| *starts)
            .count()
    }
}
