//! The running count of one geometry, taken token by token over its text.
//!
//! An array is a list of coordinates when its first member is an array, and
//! a position otherwise. A list costs one value, counted once its first
//! member is read whole; a position costs one position and no value, counted
//! once its first member is read whole; an empty array costs one value. A
//! member of a position after its first that is a container costs the values
//! it holds, itself included, and an object anywhere costs itself and every
//! value it holds. Every other node is one value.

use crate::geometry_census::{GeometryCensusError, GeometryOverLimit, GeometryPositionLimit, PositionCount};
use andromeda_ngsi_ld_number::json_value::{
    json_tokens::{JsonToken, JsonTokens},
    value_census::ValueTally,
};

/// The innermost coordinate array open around the walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenArray {
    /// No member read yet: a list or a position.
    Undecided,
    /// A list of coordinates; `counted` once its first member was read whole.
    List {
        /// Whether the list was counted as a value.
        counted: bool,
    },
    /// A position whose first member is an object, counted as a position once
    /// that object was read whole.
    PositionAfterObject,
    /// A position.
    Position,
}

/// What a value read inside the innermost open array stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// A coordinate node: the whole text, or a member of a list.
    Node,
    /// The first member of an array, which decides what the array is.
    First,
    /// A member of a position after its first.
    Ordinate,
}

/// The running count of one geometry.
pub(crate) struct Census<'a> {
    /// Positions counted so far.
    positions: usize,
    /// The most positions the geometry may hold.
    position_limit: GeometryPositionLimit,
    /// The tally every other value is counted into.
    values: &'a ValueTally,
    /// The coordinate arrays open around the walk, innermost last.
    open: Vec<OpenArray>,
    /// The containers open inside a value counted whole, whose every value is
    /// counted and none of which is read as coordinates.
    counted_depth: usize,
}

impl<'a> Census<'a> {
    /// A census of no positions under `position_limit`, counting other values
    /// into `values`.
    pub(crate) const fn new(position_limit: GeometryPositionLimit, values: &'a ValueTally) -> Census<'a> {
        Census {
            positions: 0,
            position_limit,
            values,
            open: Vec::new(),
            counted_depth: 0,
        }
    }

    /// Count the coordinates `text` holds, reading it once to its end.
    pub(crate) fn stream(mut self, text: &str) -> Result<PositionCount, GeometryCensusError> {
        let mut tokens = JsonTokens::of_text(text);
        while let Some(token) = tokens.next_token()? {
            self.read(token)?;
        }
        Ok(PositionCount::new(self.positions))
    }

    /// Count one token.
    fn read(&mut self, token: JsonToken<'_, '_>) -> Result<(), GeometryOverLimit> {
        if self.counted_depth > 0 {
            return self.read_counted(token);
        }
        match token {
            JsonToken::ArrayEnd => self.close_array(),
            JsonToken::ObjectEnd | JsonToken::MemberName(_) => Ok(()),
            JsonToken::ArrayStart => self.open_array(),
            JsonToken::ObjectStart => self.open_object(),
            JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) => self.scalar(),
        }
    }

    /// Count one token inside a value counted whole.
    fn read_counted(&mut self, token: JsonToken<'_, '_>) -> Result<(), GeometryOverLimit> {
        match token {
            JsonToken::ArrayStart | JsonToken::ObjectStart => {
                self.counted_depth += 1;
                self.count_value()
            }
            JsonToken::ArrayEnd | JsonToken::ObjectEnd => {
                self.counted_depth -= 1;
                if self.counted_depth == 0 { self.counted_whole() } else { Ok(()) }
            }
            JsonToken::MemberName(_) => Ok(()),
            JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) => self.count_value(),
        }
    }

    /// What the next value read stands for.
    fn role(&self) -> Role {
        match self.open.last() {
            None | Some(OpenArray::List { .. }) => Role::Node,
            Some(OpenArray::Undecided) => Role::First,
            Some(OpenArray::Position | OpenArray::PositionAfterObject) => Role::Ordinate,
        }
    }

    /// An array opens where the walk stands.
    fn open_array(&mut self) -> Result<(), GeometryOverLimit> {
        match self.role() {
            Role::Node => {
                self.open.push(OpenArray::Undecided);
                Ok(())
            }
            Role::First => {
                self.decide(OpenArray::List { counted: false });
                self.open.push(OpenArray::Undecided);
                Ok(())
            }
            Role::Ordinate => self.count_whole(),
        }
    }

    /// An object opens where the walk stands: counted whole, and the first
    /// member of a position when it is the first member of an array.
    fn open_object(&mut self) -> Result<(), GeometryOverLimit> {
        if self.role() == Role::First {
            self.decide(OpenArray::PositionAfterObject);
        }
        self.count_whole()
    }

    /// A scalar where the walk stands.
    fn scalar(&mut self) -> Result<(), GeometryOverLimit> {
        match self.role() {
            Role::Node => self.count_value(),
            Role::First => {
                self.decide(OpenArray::Position);
                self.count_position()
            }
            Role::Ordinate => Ok(()),
        }
    }

    /// The innermost open array closes.
    fn close_array(&mut self) -> Result<(), GeometryOverLimit> {
        match self.open.pop() {
            Some(OpenArray::Undecided) => self.count_value()?,
            Some(OpenArray::List { .. } | OpenArray::Position | OpenArray::PositionAfterObject) | None => {}
        }
        self.first_member_read()
    }

    /// A value counted whole was read to its end.
    fn counted_whole(&mut self) -> Result<(), GeometryOverLimit> {
        if self.open.last() == Some(&OpenArray::PositionAfterObject) {
            self.decide(OpenArray::Position);
            return self.count_position();
        }
        Ok(())
    }

    /// A member of the innermost open array was read whole: the list it is
    /// the first member of is counted.
    fn first_member_read(&mut self) -> Result<(), GeometryOverLimit> {
        if let Some(list @ OpenArray::List { counted: false }) = self.open.last_mut() {
            *list = OpenArray::List { counted: true };
            return self.count_value();
        }
        Ok(())
    }

    /// Settle what the innermost open array is.
    fn decide(&mut self, array: OpenArray) {
        if let Some(innermost) = self.open.last_mut() {
            *innermost = array;
        }
    }

    /// Count the container that opens here and every value it holds.
    fn count_whole(&mut self) -> Result<(), GeometryOverLimit> {
        self.counted_depth = 1;
        self.count_value()
    }

    /// Count one value.
    fn count_value(&self) -> Result<(), GeometryOverLimit> {
        self.values.admit_one().map_err(|exceeded| GeometryOverLimit::Values { limit: exceeded.limit })
    }

    /// Count one position.
    const fn count_position(&mut self) -> Result<(), GeometryOverLimit> {
        self.positions = self.positions.saturating_add(1);
        if self.positions > self.position_limit.get() {
            return Err(GeometryOverLimit::Positions { limit: self.position_limit });
        }
        Ok(())
    }
}
