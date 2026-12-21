//! The workspace rule that the NGSI-LD conformance statement answers the pro
//! forma it reproduces and cites tests the black-box suite runs.
//!
//! The statement completes the ICS pro forma of ETSI TS 104 187 V1.1.1,
//! Annex A. A release builds it from the tagged commit, which has passed every
//! gate, and the template that renders it checks nothing, so this gate is what
//! holds a released statement to the pro forma and to the suite. It fails on
//! what the template cannot print faithfully and on a citation of a test that
//! was renumbered, deleted or ignored.

mod answers;
mod citation;
mod pro_forma;
mod table_keys;
#[cfg(test)]
mod tests;

use crate::{
    conformance_statement::{answers::read_answers, citation::citation_violations, pro_forma::read_pro_forma},
    suite_test::{SuiteTest, suite_tests},
    workspace_file::read_toml_document,
};
use std::path::Path;
use toml_edit::DocumentMut;

/// The pro forma, relative to the workspace root.
const PRO_FORMA: &str = "docs/conformance-statement/pro-forma.toml";

/// The answers, relative to the workspace root.
const STATEMENT: &str = "docs/conformance-statement/statement.toml";

/// Every violation of the conformance statement in the workspace at
/// `workspace_root`, each led by the file it is in, sorted.
///
/// # Panics
///
/// Panics when a source of the suite cannot be listed, read or parsed, or
/// holds no test.
#[must_use]
pub fn conformance_statement_violations(workspace_root: &str) -> Vec<String> {
    let root = Path::new(workspace_root);
    let mut violations = Vec::new();
    let pro_forma = read_toml_document(root, PRO_FORMA, &mut violations);
    let statement = read_toml_document(root, STATEMENT, &mut violations);
    if let (Some(pro_forma), Some(statement)) = (pro_forma, statement) {
        violations.extend(statement_violations(&pro_forma, &statement, &suite_tests(root)));
    }
    violations
}

/// Assert that the conformance statement answers every item of the pro forma
/// as published and cites only tests the suite runs.
///
/// # Panics
///
/// Panics on any violation, or when a file the gate reads cannot be read or
/// parsed.
pub fn assert_conformance_statement_holds(workspace_root: &str) {
    let violations = conformance_statement_violations(workspace_root);
    assert!(
        violations.is_empty(),
        "the conformance statement must answer every item of the pro forma as published, with tests the suite runs:\n{}",
        violations.join("\n")
    );
}

/// Every violation of `statement` against `pro_forma` and the suite's
/// `tests`, each led by the file it is in, sorted.
fn statement_violations(pro_forma: &DocumentMut, statement: &DocumentMut, tests: &[SuiteTest]) -> Vec<String> {
    let mut in_pro_forma = Vec::new();
    let items = read_pro_forma(pro_forma, &mut in_pro_forma);
    let mut in_statement = Vec::new();
    let citations = read_answers(statement, &items, &mut in_statement);
    in_statement.extend(citation_violations(&citations, tests));
    let mut violations = in_pro_forma
        .into_iter()
        .map(|violation| format!("{PRO_FORMA}: {violation}"))
        .chain(in_statement.into_iter().map(|violation| format!("{STATEMENT}: {violation}")))
        .collect::<Vec<_>>();
    violations.sort();
    violations.dedup();
    violations
}
