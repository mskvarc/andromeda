//! The tests the answers cite, held against the tests of the suite.
//!
//! A cited test is evidence only when a run of its tree runs it, so an id that
//! names no test of the suite, or only an ignored one, cites nothing. An id is
//! the leading part of a test's name, so a test renamed in its descriptive
//! part alone keeps every citation of it.

use crate::suite_test::{Running, SuiteTest, test_id::SuiteTestId};
use std::collections::BTreeMap;

/// A test an answer cites.
pub(crate) struct Citation<'a> {
    /// The item the answer is for, as in `A.5.1.1/1`.
    pub(crate) item: &'a str,
    /// The cited test's id.
    pub(crate) id: SuiteTestId,
}

/// One line for each of `citations` that names no test of `tests` a run
/// runs, naming the item and the id.
pub(crate) fn citation_violations(citations: &[Citation<'_>], tests: &[SuiteTest]) -> Vec<String> {
    let mut running = BTreeMap::<&str, Running>::new();
    for test in tests {
        running
            .entry(test.id.as_str())
            .and_modify(|held| {
                if test.running == Running::Runs {
                    *held = Running::Runs;
                }
            })
            .or_insert(test.running);
    }
    citations
        .iter()
        .filter_map(|Citation { item, id }| match running.get(id.as_str()) {
            Some(Running::Runs) => None,
            Some(Running::Ignored) => Some(format!("{item}: cites {}, which names an ignored test", id.as_str())),
            None => Some(format!("{item}: cites {}, which names no test of the suite", id.as_str())),
        })
        .collect()
}
