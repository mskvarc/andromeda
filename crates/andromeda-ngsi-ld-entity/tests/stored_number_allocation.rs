//! The allocations of decoding the numbers of a stored structured value.
//!
//! A number `@value` of at most nineteen digits and no exponent, which nearly
//! every stored number is, becomes an exact decimal whose one digit word is
//! held inline, so it costs no allocation at all. The counts are those of the
//! second decode; the first warms every cache. Each figure is the difference
//! between decoding the stored array of a Property holding 2N values and one
//! holding N, so whatever both decodes pay once cancels out, and what is left
//! is the cost of N more values together with the one doubling more of the
//! vector that holds the decoded elements. The measurement counts the
//! allocations of the calling thread alone, so the other tests of the binary
//! do not disturb it.

use andromeda_ngsi_ld_entity::codec::structured_value_codec::{StoredValueError, StructuredForm};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType};

/// The values of the smaller array.
const VALUES: usize = 40;

/// The allocations 40 more values add when each costs none: the vector of
/// decoded elements grows by doubling from one element, so 80 elements take
/// one doubling more than 40.
const NO_ALLOCATION_PER_VALUE: u64 = 1;

/// The stored array of a Property holding `count` values, each spelled by
/// `spelling` from its index.
fn stored_array(count: usize, spelling: fn(usize) -> String) -> String {
    let values = (0..count).map(spelling).collect::<Vec<_>>();
    format!("[{}]", values.join(","))
}

/// The allocations of decoding `json` a second time.
fn decoding_count(attribute: &AttributeName, json: &str) -> Result<u64, StoredValueError> {
    StructuredForm::from_stored(AttributeType::Property, attribute, json)?;
    let mut outcome = Ok(());
    let counted = allocation_counter::measure(|| outcome = StructuredForm::from_stored(AttributeType::Property, attribute, json).map(drop));
    outcome.map(|()| counted.count_total)
}

/// The allocations that [`VALUES`] more values spelled by `spelling` add to
/// the decode.
fn added_allocations(spelling: fn(usize) -> String) -> Result<u64, StoredValueError> {
    let attribute = "https://example.org/reading".parse::<AttributeName>().map_err(|_| StoredValueError::NoValue)?;
    let smaller = decoding_count(&attribute, &stored_array(VALUES, spelling))?;
    let larger = decoding_count(&attribute, &stored_array(2 * VALUES, spelling))?;
    Ok(larger - smaller)
}

#[test]
fn a_bare_integer_costs_no_allocation() {
    assert_eq!(
        added_allocations(|index| format!("{}", index + 1)).expect("integers decode"),
        NO_ALLOCATION_PER_VALUE
    );
}

#[test]
fn a_negative_decimal_value_object_costs_no_allocation() {
    assert_eq!(
        added_allocations(|index| format!(r#"{{"@value":-{}.25}}"#, index + 1)).expect("decimals decode"),
        NO_ALLOCATION_PER_VALUE
    );
}

/// `100` is held as the digit 1 scaled by two places, as every spelling of
/// the value is (clause 4.6.3 keeps the value, not its spelling).
#[test]
fn a_number_with_trailing_zeros_costs_no_allocation() {
    assert_eq!(
        added_allocations(|index| format!("{}00", index + 1)).expect("integers decode"),
        NO_ALLOCATION_PER_VALUE
    );
}

#[test]
fn a_small_fraction_costs_no_allocation() {
    assert_eq!(
        added_allocations(|index| format!("0.0{}", index + 1)).expect("fractions decode"),
        NO_ALLOCATION_PER_VALUE
    );
}

#[test]
fn a_zero_costs_no_allocation() {
    assert_eq!(added_allocations(|_| "0".to_owned()).expect("zeros decode"), NO_ALLOCATION_PER_VALUE);
}

/// A short string read in place is held inline as well, so the figure is the
/// same as for a number: the baseline the numbers are held to.
#[test]
fn a_short_string_costs_no_allocation() {
    assert_eq!(
        added_allocations(|index| format!(r#""s{index}""#)).expect("strings decode"),
        NO_ALLOCATION_PER_VALUE
    );
}
