//! The `coordinates` member of a compact `GeoJSON` geometry, recorded before
//! its nesting is known.
//!
//! A geometry object's members come in any order, so the `type` that decides
//! how `coordinates` nests (IETF RFC 7946 sections 3.1.2 to 3.1.7) may follow
//! the coordinates it governs. The member is therefore recorded first, without
//! regard to its shape, as a flat tape: one byte for every array boundary and
//! every member, and one double for every ordinate. A two-dimensional position
//! costs four bytes beside its two ordinates, a fraction of what a JSON tree
//! spends on it, which allocates every array and every number token.
//!
//! An ordinate is recorded as the double nearest to the number written, read
//! from the number's text whenever the member is read from JSON text, so a
//! number no finite double stands for is recorded as a member that is not an
//! ordinate at all.
//!
//! The tape is also what an expanded geometry's `coordinates` are recorded
//! onto, whatever holds them, so one reader decides how every geometry's
//! coordinates nest and refuses them with the same reasons.
//!
//! Each array whose first member is an array (a list of positions, rings or
//! polygons) has its members counted as they are recorded, in a table beside
//! the steps indexed by the order the lists open, so a reader sizes what it
//! builds for a list without scanning ahead to the list's end, and a step
//! stays one byte.

use crate::{geometry_census::GeometryPositionLimit, tape_reader::TapeReader};
use andromeda_ngsi_ld_number::json_value::json_tokens::{JsonToken, JsonTokens};
use num_traits::ToPrimitive;
use smallvec::SmallVec;

/// The most ordinates one position holds: longitude, latitude and altitude.
const MOST_ORDINATES_PER_POSITION: usize = 3;

/// The lists a tape counts without a table on the heap: the outer list and
/// the rings of a Polygon of up to three rings, or the lines of a
/// `MultiLineString` of up to three lines.
const INLINE_LISTS: usize = 4;

/// One step of a recorded `coordinates` member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoordinateStep {
    /// An array opens.
    Open,
    /// The innermost open array closes.
    Close,
    /// A number a finite double stands for; the double is the next one the
    /// tape recorded.
    Ordinate,
    /// Any other member: a string, a boolean, null, an object, or a number no
    /// finite double stands for.
    Other,
}

/// The members of one list a tape recorded: an array whose first member is an
/// array.
///
/// The fields are 32 bits wide so the tape keeps its first lists inline at a
/// small size. A count past `u32::MAX` saturates; it only sizes what a reader
/// builds. A depth or a place past `u32::MAX` would need a tape of more than
/// four billion steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ListMembers {
    /// How many members the list holds, as far as the tape recorded them.
    members: u32,
    /// The arrays open around the list's members, the list itself included.
    depth: u32,
    /// The list the list stands in, by its place in the table, when it
    /// stands in one.
    enclosing: Option<u32>,
}

impl ListMembers {
    /// How many members the list holds, as far as the tape recorded them.
    pub(crate) fn members(self) -> usize {
        usize::try_from(self.members).unwrap_or(usize::MAX)
    }
}

/// How far a recording from text reads once the tape overflowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextCheck {
    /// The text is read to its end, so a text that is no single JSON value is
    /// refused.
    Whole,
    /// The text was validated already, so the recording stops where the tape
    /// stops recording.
    Validated,
}

/// A `coordinates` member, recorded in document order.
///
/// A tape made [`within`](CoordinateTape::within) a position limit stops
/// recording at the first position past that limit, or at the first ordinate
/// no geometry within it can hold, so what an oversized member costs does not
/// follow its size.
#[derive(Debug, Default)]
pub struct CoordinateTape {
    /// Every array boundary and member, in document order.
    steps: Vec<CoordinateStep>,
    /// The double of every [`CoordinateStep::Ordinate`], in the same order.
    ordinates: Vec<f64>,
    /// The members of every list, in the order the lists open.
    lists: SmallVec<[ListMembers; INLINE_LISTS]>,
    /// The innermost list open at the current member, by its place in
    /// `lists`.
    open_list: Option<u32>,
    /// The positions the tape records at most, when it is bounded.
    limit: Option<GeometryPositionLimit>,
    /// The positions begun so far on a bounded tape.
    positions: usize,
    /// The arrays open at the current member.
    depth: usize,
    /// The depth of the position the current member lies in, when it lies in
    /// one: an array opening inside a position is a member of it, no position.
    position_depth: Option<usize>,
    /// Whether a member past the bound was met, after which nothing is
    /// recorded.
    overflowed: bool,
}

impl CoordinateTape {
    /// Record a `coordinates` member written as JSON text.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for text that is no single JSON value, or
    /// that nests more containers than the broker reads.
    pub(crate) fn of_text(text: &str) -> Result<CoordinateTape, sonic_rs::Error> {
        let mut tape = CoordinateTape::default();
        tape.record_text(text, TextCheck::Whole)?;
        Ok(tape)
    }

    /// An empty tape for the coordinates of a geometry of at most `limit`
    /// positions.
    ///
    /// A position is an array whose first member is no array, and an array
    /// inside a position is a member of that position, as the census of a
    /// geometry counts them, so the tape overflows when a position begins past
    /// `limit` positions. A position holds at most three ordinates (IETF RFC
    /// 7946 section 3.1.1), so a member with more than three per permitted
    /// position overflows it too, whatever its nesting.
    #[must_use]
    pub fn within(limit: GeometryPositionLimit) -> CoordinateTape {
        CoordinateTape {
            limit: Some(limit),
            ..CoordinateTape::default()
        }
    }

    /// Whether the member held more than the tape was bounded to; the tape
    /// then holds the members before the first one past the bound, and
    /// nothing after it.
    #[must_use]
    pub const fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// The limit the member held more positions than, when it did.
    #[must_use]
    pub const fn exceeded(&self) -> Option<GeometryPositionLimit> {
        if self.overflowed { self.limit } else { None }
    }

    /// Record an array opening. An array opening as the first member of the
    /// array opened before it makes that array a list.
    pub fn open(&mut self) {
        if !self.overflowed {
            if self.steps.last() == Some(&CoordinateStep::Open) {
                self.begin_list();
            }
            self.count_member();
            self.steps.push(CoordinateStep::Open);
            self.depth += 1;
        }
    }

    /// Record the innermost open array closing.
    pub fn close(&mut self) {
        if !self.overflowed {
            self.steps.push(CoordinateStep::Close);
            if self.position_depth == Some(self.depth) {
                self.position_depth = None;
            }
            self.end_list();
            self.depth = self.depth.saturating_sub(1);
        }
    }

    /// Count the innermost open array, whose first member is an array, as a
    /// list standing in the innermost list open around it.
    fn begin_list(&mut self) {
        let place = u32::try_from(self.lists.len()).ok();
        self.lists.push(ListMembers {
            members: 0,
            depth: self.list_depth(),
            enclosing: self.open_list,
        });
        self.open_list = place;
    }

    /// Count a member recorded in the innermost open array toward that array,
    /// when it is the innermost open list.
    fn count_member(&mut self) {
        let depth = self.list_depth();
        if let Some(list) = self.innermost_list_place().and_then(|place| self.lists.get_mut(place))
            && list.depth == depth
        {
            list.members = list.members.saturating_add(1);
        }
    }

    /// End the innermost open list when the innermost open array, which is
    /// closing, is that list.
    fn end_list(&mut self) {
        let depth = self.list_depth();
        if let Some(list) = self.innermost_list_place().and_then(|place| self.lists.get(place))
            && list.depth == depth
        {
            self.open_list = list.enclosing;
        }
    }

    /// The arrays open at the current member, as a list counts them.
    fn list_depth(&self) -> u32 {
        u32::try_from(self.depth).unwrap_or(u32::MAX)
    }

    /// The place of the innermost open list in `lists`.
    fn innermost_list_place(&self) -> Option<usize> {
        self.open_list.and_then(|place| usize::try_from(place).ok())
    }

    /// Record a number by the double that stands for it, if a finite one
    /// does, and as a member that is no ordinate otherwise.
    pub fn number(&mut self, ordinate: Option<f64>) {
        let Some(ordinate) = ordinate.filter(|ordinate| ordinate.is_finite()) else {
            return self.other();
        };
        if self.admits(CoordinateStep::Ordinate) {
            self.count_member();
            self.steps.push(CoordinateStep::Ordinate);
            self.ordinates.push(ordinate);
        }
    }

    /// Record an integer by the double nearest to it, ties to even, which is
    /// the double the text of its digits parses to.
    pub fn integer<I: ToPrimitive + Copy>(&mut self, value: I) {
        self.number(value.to_f64());
    }

    /// Record a member that is neither an array nor a number.
    pub fn other(&mut self) {
        if self.admits(CoordinateStep::Other) {
            self.count_member();
            self.steps.push(CoordinateStep::Other);
        }
    }

    /// Whether the member `step`, which is no array, is recorded: never once
    /// the tape overflowed, and on a bounded tape only while it begins no
    /// position past the limit and adds no ordinate past what the limit's
    /// positions can hold. A member past the bound overflows the tape.
    fn admits(&mut self, step: CoordinateStep) -> bool {
        if self.overflowed {
            return false;
        }
        let Some(limit) = self.limit else {
            return true;
        };
        let begins_position = self.position_depth.is_none() && self.steps.last() == Some(&CoordinateStep::Open);
        let past_positions = begins_position && self.positions >= limit.get();
        let past_ordinates = step == CoordinateStep::Ordinate && self.ordinates.len() >= limit.get().saturating_mul(MOST_ORDINATES_PER_POSITION);
        if past_positions || past_ordinates {
            self.overflowed = true;
            return false;
        }
        if begins_position {
            self.positions += 1;
            self.position_depth = Some(self.depth);
        }
        true
    }

    /// Read the tape back from its first step.
    pub(crate) fn reader(&self) -> TapeReader<'_> {
        TapeReader::new(self.steps.iter(), self.ordinates.iter(), self.lists.iter())
    }

    /// Record the one JSON value `text` holds, its text one value the reader
    /// validated, onto what the tape recorded so far.
    ///
    /// # Errors
    ///
    /// Returns the reader's failure for text that nests more containers than
    /// the broker reads.
    pub(crate) fn record_written(&mut self, text: &str) -> Result<(), sonic_rs::Error> {
        self.record_text(text, TextCheck::Validated)
    }

    /// Record the one JSON value `text` holds, every number by the double
    /// nearest to its spelling and every object as one member.
    fn record_text(&mut self, text: &str, check: TextCheck) -> Result<(), sonic_rs::Error> {
        let mut tokens = JsonTokens::of_text(text);
        // The containers open inside an object being passed over, which is
        // recorded as one member whatever it holds.
        let mut passed_over = 0_usize;
        while let Some(token) = tokens.next_token()? {
            match (token, passed_over) {
                (JsonToken::ObjectStart, 0) => {
                    self.other();
                    passed_over = 1;
                }
                (JsonToken::ArrayStart, 0) => self.open(),
                (JsonToken::ArrayStart | JsonToken::ObjectStart, _) => passed_over += 1,
                (JsonToken::ArrayEnd | JsonToken::ObjectEnd, 0) => self.close(),
                (JsonToken::ArrayEnd | JsonToken::ObjectEnd, _) => passed_over -= 1,
                (JsonToken::Number(spelling), 0) => self.number(spelling.parse::<f64>().ok()),
                (JsonToken::Null | JsonToken::Boolean(_) | JsonToken::String(_), 0) => self.other(),
                (JsonToken::Null | JsonToken::Boolean(_) | JsonToken::Number(_) | JsonToken::String(_) | JsonToken::MemberName(_), _) => {}
            }
            if self.overflowed && check == TextCheck::Validated {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        coordinate_tape::{CoordinateStep, CoordinateTape},
        coordinate_tape_seed::CoordinateTapeSeed,
        geometry_census::{GeometryCensusLimits, GeometryPositionLimit, text_coordinates_census},
        tape_reader::TapeItem,
    };
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use num_traits::ToPrimitive;
    use serde::de::DeserializeSeed;
    use sonic_rs::Value;
    use std::{fmt::Display, iter::from_fn, num::NonZeroUsize};

    /// Every item of `tape`, in order.
    fn items(tape: &CoordinateTape) -> Vec<TapeItem> {
        let mut reader = tape.reader();
        from_fn(|| reader.next_item()).collect()
    }

    /// The tape `text` records when read from its text.
    fn streamed(text: &str) -> CoordinateTape {
        CoordinateTape::of_text(text).expect("valid JSON")
    }

    /// The tape `text` records when the JSON reader hands it to the seed.
    fn read(text: &str) -> CoordinateTape {
        let mut tape = CoordinateTape::default();
        let mut reader = sonic_rs::Deserializer::from_str(text);
        CoordinateTapeSeed::new(&mut tape)
            .deserialize(&mut reader)
            .expect("a member is read to its end");
        reader.end().expect("nothing follows the member");
        tape
    }

    /// The tape a parsed tree records when it is read through serde.
    fn of_tree(tree: &Value) -> CoordinateTape {
        let mut tape = CoordinateTape::default();
        CoordinateTapeSeed::new(&mut tape).deserialize(tree).expect("a tree is read to its end");
        tape
    }

    #[test]
    fn text_with_trailing_characters_or_no_value_records_no_tape() {
        assert!(CoordinateTape::of_text("[1, 2] x").is_err());
        assert!(CoordinateTape::of_text("[1, ").is_err());
    }

    #[test]
    fn a_text_and_the_member_the_reader_hands_over_record_the_same_tape() {
        for text in [
            "[[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0, 12.5], [0.0, 0.0]]]",
            "[14.550000000000000001, 46.05, 1e400, -0, 18446744073709551616]",
            r#"[[1, "x"], {"a": [1, {"b": 2}]}, null, true, [], [[]], "A"]"#,
            r#"{"type": "Point"}"#,
            "7",
        ] {
            pretty_assertions::assert_eq!(items(&streamed(text)), items(&read(text)), "{text}");
        }
    }

    #[test]
    fn a_text_and_its_tree_record_the_same_tape() {
        for text in [
            "[[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0, 12.5], [0.0, 0.0]]]",
            "[14.550000000000000001, 46.05, -0, 18446744073709551616]",
            r#"[[1, "x"], {"a": 1}, null, true, [], [[]]]"#,
            r#"{"type": "Point"}"#,
            "7",
        ] {
            let tree: Value = sonic_rs::from_str(text).expect("valid JSON");
            pretty_assertions::assert_eq!(items(&streamed(text)), items(&of_tree(&tree)), "{text}");
        }
    }

    /// The reader hands a negative zero over as written, so its sign reaches
    /// the tape.
    #[test]
    fn a_negative_zero_keeps_its_sign_from_text_and_from_the_reader() {
        for tape in [streamed("[-0]"), read("[-0]")] {
            let [TapeItem::Open, TapeItem::Ordinate(zero), TapeItem::Close] = items(&tape)[..] else {
                panic!("one ordinate: {:?}", items(&tape));
            };
            assert!(zero == 0.0 && zero.is_sign_negative(), "{zero}");
        }
    }

    /// The members of the array a reader just opened over `steps`, found by
    /// scanning ahead to its close, or to the end of the steps.
    fn scanned_members(steps: &[CoordinateStep]) -> usize {
        let mut depth = 0_usize;
        let mut members = 0_usize;
        for step in steps {
            match step {
                CoordinateStep::Open => {
                    members += usize::from(depth == 0);
                    depth += 1;
                }
                CoordinateStep::Close => match depth.checked_sub(1) {
                    Some(outer) => depth = outer,
                    None => break,
                },
                CoordinateStep::Ordinate | CoordinateStep::Other => members += usize::from(depth == 0),
            }
        }
        members
    }

    /// At every array a reader opens, the count of a list is the count a scan
    /// to the list's close finds, and an array whose first member is no array
    /// counts none, on tapes of every shape, an unclosed and an overflowed one
    /// among them.
    #[test]
    fn members_reads_each_list_count_as_a_scan_to_its_close_finds_it() {
        let mut tapes: Vec<CoordinateTape> = [
            r#"[[[1, 2], [3, [4]], "x", 5], [6]]"#,
            "[[[[0, 0], [1, 0], [1, 1], [0, 0]]], [[[5, 5], [6, 5], [6, 6], [5, 5]], [[5.2, 5.2], [5.4, 5.2], [5.2, 5.4], [5.2, 5.2]]]]",
            r#"[[[7]], [5, [[8]]], [[], [[]]], {"a": [1]}, []]"#,
            "[[1, 2], [3, 4], [5, 6]]",
            "[]",
            "7",
        ]
        .into_iter()
        .map(streamed)
        .collect();
        tapes.push(bounded(2, "[[1, 2], [3, 4], [5, 6], [7, 8]]"));
        let mut unclosed = CoordinateTape::default();
        unclosed.open();
        unclosed.open();
        unclosed.number(Some(1.0));
        unclosed.close();
        unclosed.open();
        tapes.push(unclosed);
        let mut lists = 0_usize;
        for tape in &tapes {
            let mut reader = tape.reader();
            let mut at = 0_usize;
            while let Some(item) = reader.next_item() {
                at += 1;
                if item == TapeItem::Open {
                    let rest = tape.steps.get(at..).unwrap_or_default();
                    let expected = if rest.first() == Some(&CoordinateStep::Open) {
                        scanned_members(rest)
                    } else {
                        0
                    };
                    lists += usize::from(rest.first() == Some(&CoordinateStep::Open));
                    pretty_assertions::assert_eq!(reader.members(), expected, "{:?} at step {at}", tape.steps);
                }
            }
        }
        assert!(lists >= 15, "{lists}");
    }

    #[test]
    fn members_of_the_lists_of_a_polygon_are_its_rings_and_their_positions() {
        let tape = streamed("[[[0, 0], [4, 0], [4, 4], [0, 0]], [[1, 1], [2, 1], [1, 2], [1, 1], [1, 1]]]");
        let mut reader = tape.reader();
        assert_eq!(reader.next_item(), Some(TapeItem::Open));
        assert_eq!(reader.members(), 2);
        assert_eq!(reader.next_item(), Some(TapeItem::Open));
        assert_eq!(reader.members(), 4);
        assert_eq!(reader.next_item(), Some(TapeItem::Open));
        assert_eq!(reader.members(), 0);
    }

    #[test]
    fn a_number_no_finite_double_stands_for_is_recorded_as_no_ordinate() {
        for tape in [streamed("[1e400, 2]"), read("[1e400, 2]")] {
            pretty_assertions::assert_eq!(items(&tape), vec![TapeItem::Open, TapeItem::Other, TapeItem::Ordinate(2.0), TapeItem::Close]);
        }
    }

    /// Assert that recording `value` records the double its decimal digits
    /// parse to.
    fn assert_integer_records_its_parsed_digits<I: ToPrimitive + Copy + Display>(value: I) {
        let parsed = value.to_string().parse::<f64>().expect("decimal digits");
        let mut tape = CoordinateTape::default();
        tape.integer(value);
        pretty_assertions::assert_eq!(items(&tape), vec![TapeItem::Ordinate(parsed)]);
    }

    /// From 2^53 on a double no longer holds every integer, so these values
    /// round, 2^53 + 1 and 2^54 + 2 to even; past 2^64 only the 128-bit
    /// widths reach.
    #[test]
    fn an_integer_of_every_width_records_the_double_its_digits_parse_to() {
        let two_53 = 1_i128 << 53;
        let wide = [
            two_53,
            two_53 + 1,
            two_53 + 3,
            (two_53 << 1) + 2,
            i128::from(i64::MAX),
            i128::from(i64::MIN),
            i128::from(u64::MAX),
            (1_i128 << 64) + 1,
            (1_i128 << 100) + (1_i128 << 47) + 1,
            i128::MAX,
            i128::MIN,
        ];
        for value in wide.into_iter().flat_map(|value| [value, value.saturating_neg()]) {
            assert_integer_records_its_parsed_digits(value);
            if let Ok(narrow) = i64::try_from(value) {
                assert_integer_records_its_parsed_digits(narrow);
            }
            if let Ok(narrow) = u64::try_from(value) {
                assert_integer_records_its_parsed_digits(narrow);
            }
            if let Ok(unsigned) = u128::try_from(value) {
                assert_integer_records_its_parsed_digits(unsigned);
            }
        }
        assert_integer_records_its_parsed_digits(u128::MAX);
        assert_integer_records_its_parsed_digits(u128::MAX - (1_u128 << 74));
    }

    /// A decimal finer than a double reads as the double nearest to it.
    #[test]
    fn a_decimal_finer_than_a_double_is_recorded_as_its_nearest_double() {
        pretty_assertions::assert_eq!(items(&streamed("14.550000000000000001")), vec![TapeItem::Ordinate(14.55)]);
    }

    /// A tree holds an ordinate as the double the reader parsed, the same
    /// double the text reads as.
    #[test]
    fn an_ordinate_finer_than_a_double_reads_as_the_same_double_from_text_and_from_a_tree() {
        let text = "[13.123456789012345678, 0.10000000000000001]";
        let tree: Value = sonic_rs::from_str(text).expect("valid JSON");
        let expected = vec![
            TapeItem::Open,
            TapeItem::Ordinate(13.123_456_789_012_346),
            TapeItem::Ordinate(0.1),
            TapeItem::Close,
        ];
        pretty_assertions::assert_eq!(items(&streamed(text)), expected);
        pretty_assertions::assert_eq!(items(&of_tree(&tree)), expected);
    }

    /// The tape `coordinates`, JSON text, records within a limit of
    /// `positions` when the JSON reader hands it to the seed.
    fn bounded(positions: usize, coordinates: &str) -> CoordinateTape {
        let mut tape = CoordinateTape::within(GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit")));
        CoordinateTapeSeed::new(&mut tape)
            .deserialize(&mut sonic_rs::Deserializer::from_str(coordinates))
            .expect("read to its end");
        tape
    }

    /// A tape bounded to a geometry of two positions records two positions of
    /// any dimension; the third position ends the recording before its first
    /// ordinate.
    #[test]
    fn a_bounded_tape_stops_recording_at_the_first_position_past_the_bound() {
        let flat = bounded(2, "[[1, 2], [3, 4]]");
        assert!(!flat.overflowed());
        pretty_assertions::assert_eq!(flat.exceeded(), None);
        let elevated = bounded(2, "[[1, 2, 3], [4, 5, 6]]");
        assert!(!elevated.overflowed());
        pretty_assertions::assert_eq!(elevated.ordinates.len(), 6);

        let past = bounded(2, "[[[1, 2], [3, 4], [5, 6], [1, 2]]]");
        assert!(past.overflowed());
        pretty_assertions::assert_eq!(past.ordinates.len(), 4);
        pretty_assertions::assert_eq!(past.exceeded().map(GeometryPositionLimit::get), Some(2));
    }

    /// Clause 6.3.2: whatever its nesting, a member holding more ordinates
    /// than the limit's positions can hold is past the bound, so one array of
    /// many numbers costs no more than the bound.
    #[test]
    fn a_bounded_tape_stops_at_the_first_ordinate_no_position_within_the_bound_holds() {
        let past = bounded(2, "[1, 2, 3, 4, 5, 6, 7, 8]");
        assert!(past.overflowed());
        pretty_assertions::assert_eq!(past.ordinates.len(), 6);
    }

    /// A position is an array whose first member is no array, as the census
    /// counts it, so a position of strings begins a position too.
    #[test]
    fn a_position_whose_first_member_is_no_number_counts_as_a_position() {
        assert!(bounded(1, r#"[["a", "b"], [1, 2]]"#).overflowed());
        assert!(!bounded(2, r#"[["a", "b"], [1, 2]]"#).overflowed());
    }

    /// A tape bounded to the positions the census counts in a member records
    /// it whole, and one bounded to a position fewer overflows, whatever the
    /// shape of the member.
    #[test]
    fn a_bounded_tape_overflows_exactly_past_the_positions_the_census_counts() {
        let limits = |positions: usize| GeometryCensusLimits {
            positions: GeometryPositionLimit::new(NonZeroUsize::new(positions).expect("a positive limit")),
            values: JsonValueLimit::new(NonZeroUsize::MAX),
        };
        for coordinates in [
            "[1, 2]",
            "[[1, 2], [3, 4, 5]]",
            "[[[0, 0], [1, 0], [1, 1], [0, 0]], [[0.2, 0.2], [0.4, 0.2], [0.2, 0.4], [0.2, 0.2]]]",
            "[[[[0, 0], [1, 0], [1, 1], [0, 0]]], [[[5, 5], [6, 5], [6, 6], [5, 5]]]]",
            r#"[[0, 0, [1, [2]]], ["a", "b"], [3, 4]]"#,
        ] {
            let counted = text_coordinates_census(coordinates, limits(usize::MAX))
                .expect("the census counts the member")
                .get();
            assert!(!bounded(counted, coordinates).overflowed(), "{coordinates}");
            if counted > 1 {
                assert!(bounded(counted - 1, coordinates).overflowed(), "{coordinates}");
            }
        }
    }

    /// An array inside a position is a member of it, as the census counts it,
    /// so the position after it is the second.
    #[test]
    fn an_array_inside_a_position_is_no_position() {
        assert!(!bounded(1, "[0, 0, [1]]").overflowed());
        assert!(!bounded(2, "[[0, 0, [1, [2]]], [3, 4]]").overflowed());
        assert!(bounded(1, "[[0, 0, [1]], [3, 4]]").overflowed());
    }

    /// Nothing is recorded after the bound, whatever follows it.
    #[test]
    fn a_bounded_tape_records_nothing_after_it_overflowed() {
        let limit = GeometryPositionLimit::new(NonZeroUsize::MIN);
        let mut tape = CoordinateTape::within(limit);
        CoordinateTapeSeed::new(&mut tape)
            .deserialize(&sonic_rs::json!([[1, 2, 3, 4], [], "x", [[5]]]))
            .expect("read to its end");
        assert!(tape.overflowed());
        let steps = tape.steps.len();
        tape.open();
        tape.number(Some(1.0));
        tape.other();
        tape.close();
        pretty_assertions::assert_eq!(tape.steps.len(), steps);
    }
}
