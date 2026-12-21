//! The workspace rule that no two tests of the black-box suite share an id.
//!
//! A test of the suite is known by its id, the leading part of its name up to
//! its number. Issues and reviews cite tests by id, and a run filtered by an id
//! runs every test whose name starts with it, so an id two tests hold cannot
//! say which of them it means. The gate reads every test of the suite, those
//! its macros define included, and fails on each id more than one test holds,
//! naming every test that holds it.

use crate::suite_test::{SuiteTest, suite_tests};
use std::{collections::BTreeMap, path::Path};

/// Assert that no two tests of the suite share an id.
///
/// # Panics
///
/// Panics on any id two tests share, or when the suite's sources cannot be
/// read or parsed or hold no test.
pub fn assert_no_shared_test_ids(workspace_root: &str) {
    let shared = shared_test_ids(&suite_tests(Path::new(workspace_root)));
    assert!(
        shared.is_empty(),
        "tests of the suite share an id, so a citation of it or a run filtered by it cannot tell them apart; give the later test a number no other test of its group holds, or each port of one case a two-digit ordinal after its number:\n{}",
        shared.join("\n")
    );
}

/// One line for each id more than one of `tests` holds, naming the id and
/// each test that holds it, ordered by id.
fn shared_test_ids(tests: &[SuiteTest]) -> Vec<String> {
    let mut holders = BTreeMap::<&str, Vec<&SuiteTest>>::new();
    for test in tests {
        holders.entry(test.id.as_str()).or_default().push(test);
    }
    holders
        .into_iter()
        .filter(|(_, tests)| tests.len() > 1)
        .map(|(id, tests)| {
            let named = tests.iter().map(|test| test.report()).collect::<Vec<_>>();
            format!("{id}: {}", named.join(", "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{shared_test_id::shared_test_ids, suite_test::tests_of};
    use pretty_assertions::assert_eq;

    fn shared(sources: &[(&str, &str)]) -> Vec<String> {
        let parsed = sources.iter().map(|(path, text)| (*path, syn::parse_file(text).unwrap())).collect::<Vec<_>>();
        let borrowed = parsed.iter().map(|(path, syntax)| (*path, syntax)).collect::<Vec<_>>();
        shared_test_ids(&tests_of(&borrowed))
    }

    #[test]
    fn two_tests_of_one_id_in_different_trees_are_reported_together() {
        let first = "#[gtest]\n#[tokio::test]\nasync fn n_csr_qry_9013_a_filter_reads_each_member() -> Result<()> { Ok(()) }\n";
        let second = "\n#[gtest]\n#[tokio::test]\nasync fn n_csr_qry_9013_a_filter_compares_by_json_type() -> Result<()> { Ok(()) }\n";
        assert_eq!(
            shared(&[
                ("tools/andromeda-test-suite/tests/distributed/registration/query/n_csr_qry_9013.rs", first),
                ("tools/andromeda-test-suite/tests/ngsi_ld/registration/query/n_csr_qry_9013.rs", second),
            ]),
            [
                "n_csr_qry_9013: tools/andromeda-test-suite/tests/distributed/registration/query/n_csr_qry_9013.rs:3: n_csr_qry_9013_a_filter_reads_each_member, \
                 tools/andromeda-test-suite/tests/ngsi_ld/registration/query/n_csr_qry_9013.rs:4: n_csr_qry_9013_a_filter_compares_by_json_type"
            ]
        );
    }

    #[test]
    fn tests_of_distinct_ids_pass() {
        let first = "#[gtest]\n#[tokio::test]\nasync fn n_csr_qry_9013_a_filter_reads_each_member() -> Result<()> { Ok(()) }\n";
        let second = "#[gtest]\n#[tokio::test]\nasync fn n_csr_qry_9020_a_filter_compares_by_json_type() -> Result<()> { Ok(()) }\n";
        assert_eq!(
            shared(&[
                ("tools/andromeda-test-suite/tests/distributed/registration/query/n_csr_qry_9013.rs", first),
                ("tools/andromeda-test-suite/tests/ngsi_ld/registration/query/n_csr_qry_9020.rs", second),
            ]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_port_with_an_ordinal_does_not_share_the_id_of_its_number() {
        let source = "
            #[gtest]
            #[tokio::test]
            async fn e019_01_06_01_query_with_full_scope() -> Result<()> { Ok(()) }
            #[gtest]
            #[tokio::test]
            async fn e019_01_06_02_query_with_plus_matching() -> Result<()> { Ok(()) }
        ";
        assert_eq!(shared(&[("tools/andromeda-test-suite/tests/etsi/e019_01.rs", source)]), Vec::<String>::new());
    }
}
