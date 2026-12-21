//! The id a test of the black-box suite is known by: the leading part of its
//! name up to its number.
//!
//! Issues and reviews cite a test by its id, and a run filtered by an id
//! selects the tests whose names start with it, so an id is read one way
//! wherever a test is named. It takes one of four forms.
//!
//! - A letter (`n`, `o`, `a` or `p`), a group and an operation of three
//!   lowercase letters or digits each, and a four-digit number, as in
//!   `n_ent_cre_0001`.
//! - `c` and the one or more numbers of an annex C example, as in
//!   `c_5_10_0001`.
//! - A port of the `etsi` tree: `e` or `d` with a three-digit number, then
//!   two-digit numbers, as in `e019_01_06_01`, and for a distributed port its
//!   registration mode, as in `d011_01_01_inc`.
//! - A port of the `interoperability` tree: `iop` and a three-digit number,
//!   then two-digit numbers, as in `iop_001_03_02_01`.

/// The letters that open an id of the first form.
const LETTERS: [&str; 4] = ["n", "o", "a", "p"];

/// The registration modes a distributed port of the `etsi` tree names after
/// its numbers.
const REGISTRATION_MODES: [&str; 4] = ["inc", "exc", "aux", "red"];

/// The id of a test of the black-box suite.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SuiteTestId(String);

impl SuiteTestId {
    /// The id a test's function name starts with, or `None` when it starts
    /// with none.
    pub(crate) fn of_test_name(name: &str) -> Option<SuiteTestId> {
        let segments = name.split('_').collect::<Vec<_>>();
        let id = segments.get(..id_length(&segments)?)?;
        Some(SuiteTestId(id.join("_")))
    }

    /// The id `spelt` is, or `None` when it is no id or a test name that goes
    /// on past its id.
    pub(crate) fn parse(spelt: &str) -> Option<SuiteTestId> {
        SuiteTestId::of_test_name(spelt).filter(|id| id.as_str() == spelt)
    }

    /// The id as it is written.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// How many leading segments of a name its id spans, or `None` when the
/// name opens with no id.
fn id_length(segments: &[&str]) -> Option<usize> {
    match segments {
        [letter, group, operation, number, ..] if LETTERS.contains(letter) && is_code(group) && is_code(operation) && is_number(number, 4) => Some(4),
        ["c", numbers @ ..] => match numbers.iter().take_while(|segment| is_any_number(segment)).count() {
            0 => None,
            count => Some(1 + count),
        },
        ["iop", number, rest @ ..] if is_number(number, 3) => Some(2 + two_digit_numbers(rest)),
        [port, rest @ ..] if port.strip_prefix(['e', 'd']).is_some_and(|number| is_number(number, 3)) => {
            let numbers = two_digit_numbers(rest);
            let mode = rest.get(numbers).is_some_and(|segment| REGISTRATION_MODES.contains(segment));
            Some(1 + numbers + usize::from(mode))
        }
        [..] => None,
    }
}

/// How many leading segments are two-digit numbers.
fn two_digit_numbers(segments: &[&str]) -> usize {
    segments.iter().take_while(|segment| is_number(segment, 2)).count()
}

/// Whether a segment is a number of exactly `digits` digits.
fn is_number(segment: &str, digits: usize) -> bool {
    segment.len() == digits && is_any_number(segment)
}

/// Whether a segment is a number of one or more digits.
fn is_any_number(segment: &str) -> bool {
    !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether a segment is a group or operation code: three lowercase letters or
/// digits.
fn is_code(segment: &str) -> bool {
    segment.len() == 3 && segment.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use crate::suite_test::test_id::SuiteTestId;
    use pretty_assertions::assert_eq;

    fn id(name: &str) -> Option<String> {
        SuiteTestId::of_test_name(name).map(|id| id.as_str().to_owned())
    }

    #[test]
    fn a_test_written_for_the_suite_is_known_by_its_letter_group_operation_and_number() {
        assert_eq!(
            id("n_ent_cre_0001_a_minimal_entity_is_created_and_reads_back").as_deref(),
            Some("n_ent_cre_0001")
        );
        assert_eq!(
            id("o_att_app_0002_an_appended_decimal_keeps_every_written_digit").as_deref(),
            Some("o_att_app_0002")
        );
        assert_eq!(id("a_upg_geo_0001_the_geometry_strings_read_back").as_deref(), Some("a_upg_geo_0001"));
        assert_eq!(id("p_dor_exp_0001_an_entity_expires").as_deref(), Some("p_dor_exp_0001"));
    }

    #[test]
    fn an_annex_c_test_is_known_by_every_number_of_its_example() {
        assert_eq!(id("c_3_0001_the_context_source_registration_round_trips").as_deref(), Some("c_3_0001"));
        assert_eq!(id("c_5_10_0001_the_attribute_list_names_known_attributes").as_deref(), Some("c_5_10_0001"));
    }

    #[test]
    fn a_port_is_known_by_every_number_and_its_registration_mode() {
        assert_eq!(id("e019_25_query_all_entities_with_local_flag").as_deref(), Some("e019_25"));
        assert_eq!(id("e019_01_06_01_query_with_full_scope").as_deref(), Some("e019_01_06_01"));
        assert_eq!(id("d011_02_inc_query_the_context_broker_with_local_flag").as_deref(), Some("d011_02_inc"));
        assert_eq!(id("d011_01_01_red_query_the_context_broker_with_type").as_deref(), Some("d011_01_01_red"));
        assert_eq!(
            id("iop_001_03_02_01_create_partial_parking_1_with_default_context").as_deref(),
            Some("iop_001_03_02_01")
        );
    }

    #[test]
    fn a_name_that_is_its_id_alone_is_known_by_all_of_it() {
        assert_eq!(id("n_ent_cre_0001").as_deref(), Some("n_ent_cre_0001"));
        assert_eq!(id("e010_07_01_02").as_deref(), Some("e010_07_01_02"));
    }

    #[test]
    fn a_citation_is_an_id_only_when_it_is_the_whole_id() {
        let parse = |spelt: &str| SuiteTestId::parse(spelt).map(|id| id.as_str().to_owned());
        assert_eq!(parse("n_ent_cre_0001").as_deref(), Some("n_ent_cre_0001"));
        assert_eq!(parse("d011_01_01_inc").as_deref(), Some("d011_01_01_inc"));
        assert_eq!(parse("iop_001_03_02_01").as_deref(), Some("iop_001_03_02_01"));
        assert_eq!(parse("n_ent_cre_0001_a_minimal_entity_is_created_and_reads_back"), None);
        assert_eq!(parse("n_ent_cre_001"), None);
        assert_eq!(parse("entity::create"), None);
    }

    #[test]
    fn a_name_opening_with_no_id_has_none() {
        assert_eq!(id("keeping_leaves_only_the_named_attributes"), None);
        assert_eq!(id("n_ent_cre_001_a_three_digit_number"), None);
        assert_eq!(id("x_ent_cre_0001_an_unknown_letter"), None);
        assert_eq!(id("n_entity_cre_0001_a_long_group"), None);
        assert_eq!(id("c_the_example_without_a_number"), None);
        assert_eq!(id("e19_01_a_two_digit_port"), None);
        assert_eq!(id("iop_1_01_a_one_digit_case"), None);
    }
}
