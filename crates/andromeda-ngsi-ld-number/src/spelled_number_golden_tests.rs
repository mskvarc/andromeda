//! Pins the bytes a spelled number and an exact number are written as.

use crate::{JsonNumber, spelled_number::SpelledNumber};
use pretty_assertions::assert_eq;

const SPELLINGS: [&str; 8] = ["0", "-0", "1.50", "1E-7", "1E3", "-2.5E-400", "15E+299", "18446744073709551616"];

#[test]
fn golden_spelled_numbers_are_written_unchanged_alone() {
    assert_eq!(
        SPELLINGS.map(|spelling| sonic_rs::to_string(&SpelledNumber(spelling)).expect("writable")),
        ["0", "-0", "1.50", "1E-7", "1E3", "-2.5E-400", "15E+299", "18446744073709551616"]
    );
}

#[test]
fn golden_spelled_numbers_are_written_unchanged_inside_an_array() {
    let spelled = SPELLINGS.map(SpelledNumber);
    assert_eq!(
        sonic_rs::to_string(&spelled).expect("writable"),
        "[0,-0,1.50,1E-7,1E3,-2.5E-400,15E+299,18446744073709551616]"
    );
    assert_eq!(
        sonic_rs::to_string(&(SpelledNumber("1E3"), [SpelledNumber("1.50")])).expect("writable"),
        "[1E3,[1.50]]"
    );
}

#[test]
fn golden_exact_numbers_are_written_in_their_canonical_spelling() {
    let written = SPELLINGS.map(|spelling| {
        spelling.parse::<JsonNumber>().map_or_else(
            |refusal| format!("refused: {refusal}"),
            |number| sonic_rs::to_string(&number).expect("writable"),
        )
    });
    assert_eq!(written, ["0", "0", "1.5", "1e-7", "1000", "-2.5e-400", "15e+299", "18446744073709551616"]);
}
