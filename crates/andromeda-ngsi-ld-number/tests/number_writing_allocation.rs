//! The allocations of writing exact numbers as JSON: 16 and 32 numbers in the
//! plain spellings a client writes, so the cost per number is pinned along
//! with the fixed cost, and one number whose spelling carries an exponent.
//!
//! Each run writes into a text with room for what it writes. The measurement
//! counts the allocations of the calling thread alone, so the other tests of
//! the binary do not disturb it. A change that moves a count updates its
//! pinned figure in the same change.

use andromeda_ngsi_ld_number::JsonNumber;
use std::str::FromStr;

/// The numbers of the smaller run.
const NUMBERS: usize = 16;

/// Allocations writing 16 and 32 numbers in plain spellings.
const PLAIN_NUMBER_ALLOCATIONS: [u64; 2] = [0, 0];

/// Allocations writing one number whose spelling carries an exponent.
const EXPONENT_NUMBER_ALLOCATIONS: u64 = 4;

/// The plain spellings the runs cycle through: fractions, negatives, an
/// integer with trailing zeros, and the edges of the plain range.
const SPELLINGS: [&str; 8] = [
    "21.5",
    "-3",
    "0.05",
    "100",
    "1000000000000000",
    "0.000001",
    "18446744073709551615",
    "-123456789.0123456789",
];

/// The allocations of writing `numbers` into a text with room for it, and
/// the text written, when the writing succeeds.
fn counted_writing<T: serde::Serialize>(numbers: &T) -> (u64, Option<String>) {
    let mut written = Vec::with_capacity(4096);
    let mut outcome = None;
    let measured = allocation_counter::measure(|| outcome = Some(sonic_rs::to_writer(&mut written, numbers)));
    let text = outcome.and_then(Result::ok).and_then(|()| String::from_utf8(written).ok());
    (measured.count_total, text)
}

#[test]
fn writing_numbers_in_plain_spellings_makes_the_pinned_allocations() {
    let counts = [NUMBERS, 2 * NUMBERS].map(|count| {
        let spellings: Vec<&str> = SPELLINGS.iter().copied().cycle().take(count).collect();
        let numbers: Vec<JsonNumber> = spellings.iter().map(|spelling| JsonNumber::from_str(spelling).expect("a number")).collect();
        let (allocations, written) = counted_writing(&numbers);
        assert_eq!(written, Some(format!("[{}]", spellings.join(","))));
        allocations
    });
    assert_eq!(counts, PLAIN_NUMBER_ALLOCATIONS);
}

#[test]
fn writing_a_number_whose_spelling_carries_an_exponent_makes_the_pinned_allocations() {
    let number = JsonNumber::from_str("1E-7").expect("a number");
    assert_eq!(counted_writing(&number), (EXPONENT_NUMBER_ALLOCATIONS, Some(String::from("1e-7"))));
}
