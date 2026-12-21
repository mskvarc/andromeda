//! The answers of the statement, its A.2 identification and its A.4 answer.
//!
//! TS 104 187 clause A.1.3 asks for an explicit answer to every item, so every
//! item of the pro forma has one, `Y` or `N`, and nothing else is answered.
//! Each answer names its item in a comment after its header, so the file reads
//! without the pro forma beside it, and cites one to three tests by id. An
//! item answered `N` says why in a note.

use crate::{
    conformance_statement::{
        citation::Citation,
        pro_forma::PublishedItem,
        table_keys::{missing_text, unknown_keys},
    },
    suite_test::test_id::SuiteTestId,
};
use std::str::FromStr;
use strum::EnumString;
use toml_edit::{DocumentMut, Item, Table, TableLike};

/// The keys an answer may hold.
const ANSWER_KEYS: [&str; 3] = ["support", "evidence", "notes"];

/// The most tests an answer cites.
const MOST_CITED_TESTS: usize = 3;

/// An answer's support for its item, as the Support column of the pro forma
/// spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString)]
enum Support {
    /// The item is supported.
    #[strum(serialize = "Y")]
    Supported,
    /// The item is not supported.
    #[strum(serialize = "N")]
    Unsupported,
}

/// The A.4 answer, whether every mandatory capability is implemented, as TS
/// 104 187 clause A.4 spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString)]
enum MandatoryImplemented {
    /// Every mandatory capability is implemented.
    Yes,
    /// Some mandatory capability is not.
    No,
}

/// The tests the answers of `document` cite, each answer held against the
/// item of `items` it answers. What the statement gets wrong is recorded in
/// `violations`, each led by the item or table it concerns.
pub(crate) fn read_answers<'a>(document: &'a DocumentMut, items: &[PublishedItem], violations: &mut Vec<String>) -> Vec<Citation<'a>> {
    match document.get("statement").and_then(Item::as_table_like) {
        Some(statement) => missing_text(statement, "statement", &["answered_against"], violations),
        None => violations.push("has no [statement]".to_owned()),
    }
    match document.get("identification").and_then(Item::as_table_like) {
        Some(identification) => empty_fields(identification, "identification", violations),
        None => violations.push("has no [identification]".to_owned()),
    }
    if document
        .get("global")
        .and_then(|global| global.get("all_mandatory_implemented"))
        .and_then(Item::as_str)
        .is_none_or(|answer| MandatoryImplemented::from_str(answer).is_err())
    {
        violations.push("A.4: all_mandatory_implemented is neither Yes nor No".to_owned());
    }
    let Some(answers) = document.get("answers").and_then(Item::as_table) else {
        violations.push("has no [answers]".to_owned());
        return Vec::new();
    };
    for item in items {
        match answers.get(&item.reference) {
            Some(answer) => header_violations(answer, item, violations),
            None => violations.push(format!("{}: the item has no answer", item.reference)),
        }
    }
    answers
        .iter()
        .flat_map(|(reference, answer)| {
            if !items.iter().any(|item| item.reference == reference) {
                violations.push(format!("{reference}: answers an item the pro forma does not have"));
                return Vec::new();
            }
            let Some(answer) = answer.as_table_like() else {
                violations.push(format!("{reference}: the answer is no table"));
                return Vec::new();
            };
            answer_citations(reference, answer, violations)
        })
        .collect()
}

/// Record in `violations`, under its dotted path `path`, each field of
/// `table` that is not filled in with text, at any depth.
fn empty_fields(table: &dyn TableLike, path: &str, violations: &mut Vec<String>) {
    for (key, field) in table.iter() {
        let path = format!("{path}.{key}");
        match field.as_table_like() {
            Some(table) => empty_fields(table, &path, violations),
            None if field.as_str().is_none_or(str::is_empty) => violations.push(format!("{path}: is not filled in")),
            None => {}
        }
    }
}

/// Record in `violations` an `answer` whose header does not name `item` as
/// the pro forma does.
fn header_violations(answer: &Item, item: &PublishedItem, violations: &mut Vec<String>) {
    let PublishedItem { reference, name } = item;
    match answer.as_table().and_then(header_comment) {
        Some(named) if named == name.as_str() => {}
        Some(named) => violations.push(format!("{reference}: the header names the item {named}, which the pro forma names {name}")),
        None => violations.push(format!("{reference}: the header does not name the item, {name}, in a comment after it")),
    }
}

/// The comment after `table`'s header, without its `#` and the white space
/// around it.
fn header_comment(table: &Table) -> Option<&str> {
    table
        .decor()
        .suffix()
        .and_then(|suffix| suffix.as_str())
        .and_then(|suffix| suffix.trim().strip_prefix('#'))
        .map(str::trim)
}

/// The tests `answer` to the item `reference` cites, with what it gets wrong
/// recorded in `violations`.
fn answer_citations<'a>(reference: &'a str, answer: &'a dyn TableLike, violations: &mut Vec<String>) -> Vec<Citation<'a>> {
    unknown_keys(answer, reference, &ANSWER_KEYS, violations);
    let support = answer.get("support").and_then(Item::as_str).and_then(|support| Support::from_str(support).ok());
    let notes = answer.get("notes").map(Item::as_str);
    match (support, notes) {
        (None, _) => violations.push(format!("{reference}: support is neither Y nor N")),
        (_, Some(None)) => violations.push(format!("{reference}: notes are not text")),
        (Some(Support::Unsupported), None | Some(Some(""))) => violations.push(format!("{reference}: an item answered N gives no note saying why")),
        (Some(Support::Supported | Support::Unsupported), Some(Some(_)) | None) => {}
    }
    let evidence = answer
        .get("evidence")
        .and_then(Item::as_array)
        .map_or_default(|evidence| evidence.iter().collect::<Vec<_>>());
    if evidence.is_empty() || evidence.len() > MOST_CITED_TESTS {
        violations.push(format!("{reference}: evidence names {} tests, not one to three", evidence.len()));
    }
    let mut citations = Vec::<Citation<'a>>::new();
    for entry in evidence {
        match entry.as_str().and_then(SuiteTestId::parse) {
            Some(id) if citations.iter().any(|cited| cited.id == id) => {
                violations.push(format!("{reference}: evidence names {} twice", id.as_str()));
            }
            Some(id) => citations.push(Citation { item: reference, id }),
            None => violations.push(format!(
                "{reference}: evidence entry {} is no test id such as n_ent_cre_0001",
                entry.to_string().trim()
            )),
        }
    }
    citations
}
