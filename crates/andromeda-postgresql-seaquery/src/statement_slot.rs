//! A slot: the place in a statement's text of a value the statement is run
//! with, rather than one its expression tree holds.
//!
//! A statement whose text depends only on its shape is rendered once and run
//! many times with other values ([`crate::statement_shapes`]), so the values
//! cannot live in the tree it renders. Each is supplied to the run instead
//! ([`crate::statement_arguments::StatementArguments`]), and the tree names it by
//! its slot. A slot stands in the tree as a marker until the statement is
//! rendered: its number between NUL characters, which no identifier, literal
//! or keyword of a PostgreSQL statement can hold, so a marker cannot collide
//! with anything else the statement says. sea-query writes a keyword and a
//! custom expression with one write each, so the statement text sees each
//! marker whole.
//!
//! A slot numbered in place stands as a keyword, which sea-query never
//! parenthesises as an operand, as it never parenthesises a value: the text
//! reads `"id" = $1` as it would with the value in the tree. A slot numbered
//! after the statement's values stands as a custom expression, as an argument
//! in an encoding of its own always has.

use sea_query::{DynIden, Expr, Keyword, SimpleExpr};

/// The NUL character delimiting a slot marker.
const DELIMITER: char = '\u{0}';

/// The place of one value a statement is run with, numbered in supply order.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Slot {
    /// The position of the value among the values the run is supplied.
    index: usize,
    /// Where the value's marker is numbered.
    numbering: SlotNumbering,
}

/// Where the marker of a slot is numbered among the statement's markers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum SlotNumbering {
    /// Where the slot stands in the text, as a value of the expression tree
    /// is.
    InPlace,
    /// After every other marker of the statement, in slot order, as an
    /// argument in an encoding of its own is.
    AfterValues,
}

impl SlotNumbering {
    /// The character after the opening delimiter of a marker numbered so.
    const fn tag(self) -> char {
        match self {
            SlotNumbering::InPlace => 'v',
            SlotNumbering::AfterValues => 'x',
        }
    }

    /// The numbering a marker's tag character stands for.
    const fn of_tag(tag: char) -> Option<SlotNumbering> {
        match tag {
            'v' => Some(SlotNumbering::InPlace),
            'x' => Some(SlotNumbering::AfterValues),
            _ => None,
        }
    }
}

impl Slot {
    /// The slot of the value supplied at `index`, numbered as `numbering`
    /// says.
    pub(crate) const fn new(index: usize, numbering: SlotNumbering) -> Slot {
        Slot { index, numbering }
    }

    /// The position of the slot's value among the values a run is supplied.
    pub(crate) const fn index(self) -> usize {
        self.index
    }

    /// Where the slot's marker is numbered.
    pub(crate) const fn numbering(self) -> SlotNumbering {
        self.numbering
    }

    /// The expression standing for the slot in a statement.
    #[must_use]
    pub fn expr(self) -> SimpleExpr {
        match self.numbering {
            SlotNumbering::InPlace => SimpleExpr::Keyword(Keyword::Custom(DynIden::from(self.marker()))),
            SlotNumbering::AfterValues => Expr::cust(self.marker()),
        }
    }

    /// The marker the slot stands as until the statement is rendered.
    fn marker(self) -> String {
        format!("{DELIMITER}{}{}{DELIMITER}", self.numbering.tag(), self.index)
    }

    /// The slot `text` is the whole marker of, or `None` when `text` is no
    /// marker.
    pub(crate) fn of_marker(text: &str) -> Option<Slot> {
        Slot::of_marker_body(text.strip_prefix(DELIMITER)?.strip_suffix(DELIMITER)?)
    }

    /// The slot a marker stands for, from the marker without its delimiters.
    pub(crate) fn of_marker_body(body: &str) -> Option<Slot> {
        let mut characters = body.chars();
        let numbering = SlotNumbering::of_tag(characters.next()?)?;
        let index = characters.as_str().parse().ok()?;
        Some(Slot { index, numbering })
    }

    /// Whether `text` holds a slot marker, or part of one.
    pub(crate) fn marks(text: &str) -> bool {
        text.contains(DELIMITER)
    }

    /// The pieces of `text` between marker delimiters: text at even
    /// positions, a marker body at odd ones.
    pub(crate) fn pieces(text: &str) -> impl Iterator<Item = &str> {
        text.split(DELIMITER)
    }
}

impl From<Slot> for SimpleExpr {
    fn from(slot: Slot) -> SimpleExpr {
        slot.expr()
    }
}

#[cfg(test)]
mod tests {
    use crate::statement_slot::{Slot, SlotNumbering};
    use pretty_assertions::assert_eq;

    #[test]
    fn a_marker_names_its_slot_and_its_numbering() {
        for slot in [Slot::new(0, SlotNumbering::InPlace), Slot::new(41, SlotNumbering::AfterValues)] {
            assert_eq!(Slot::of_marker(&slot.marker()), Some(slot));
        }
    }

    #[test]
    fn text_that_is_no_whole_marker_names_no_slot() {
        for text in ["v1", "\u{0}v1", "\u{0}q1\u{0}", "\u{0}v\u{0}", "\u{0}v1x\u{0}", "a\u{0}v1\u{0}"] {
            assert_eq!(Slot::of_marker(text), None, "{text:?}");
        }
    }
}
