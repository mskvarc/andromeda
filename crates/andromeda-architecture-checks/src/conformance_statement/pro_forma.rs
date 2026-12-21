//! The pro forma: its items in published order, each in a table of a group,
//! and the corrections and remarks that concern them.
//!
//! An item a correction marks keeps the published Clauses value beside the
//! corrected one, so the statement shows what it changed. A correction either
//! records how the statement handles a defect, beside the published text or an
//! observation, or corrects the Clauses of the items that mark it, and never
//! both. A remark records a gap only ETSI can close.

use crate::conformance_statement::table_keys::{missing_text, unknown_keys};
use std::{collections::BTreeSet, str::FromStr};
use strum::EnumString;
use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

/// The keys a table of the pro forma may hold.
const TABLE_KEYS: [&str; 4] = ["id", "group", "title", "items"];

/// The keys an item may hold.
const ITEM_KEYS: [&str; 7] = ["n", "feature", "subfeature", "clauses", "published_clauses", "mnemonic", "marks"];

/// The keys a correction or remark may hold.
const FINDING_KEYS: [&str; 8] = ["id", "kind", "title", "applies_to", "published", "observation", "handling", "reason"];

/// The methods a Subfeature names: the HTTP methods the bindings of ETSI GS
/// CIM 009 V1.9.1 clause 6 use.
const HTTP_METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// An item of the pro forma, as its answer names it.
pub(crate) struct PublishedItem {
    /// The item's table and number, as in `A.5.2.22/2`.
    pub(crate) reference: String,
    /// The item's Feature, then its Subfeature where it has one, as in
    /// `/temporal/entities/{entityId} DELETE`.
    pub(crate) name: String,
}

/// What a correction or remark of the pro forma is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString)]
#[strum(serialize_all = "kebab-case")]
enum FindingKind {
    /// A defect of the published pro forma and how the statement handles it.
    Correction,
    /// A gap only ETSI can close, which the statement leaves open.
    Remark,
}

/// A correction or remark with an id and a known kind.
struct Finding<'a> {
    /// The id items mark it by, as in `C2`.
    id: &'a str,
    /// What it is.
    kind: FindingKind,
    /// Its table in the pro forma.
    table: &'a Table,
}

/// Every item of `document` in published order. What the pro forma gets
/// wrong is recorded in `violations`, each led by the item, table,
/// correction or remark it concerns.
pub(crate) fn read_pro_forma(document: &DocumentMut, violations: &mut Vec<String>) -> Vec<PublishedItem> {
    if let Some(pro_forma) = document.get("pro_forma").and_then(Item::as_table_like) {
        missing_text(pro_forma, "pro_forma", &["document", "version"], violations);
    } else {
        violations.push("has no [pro_forma]".to_owned());
    }
    let groups = tables_of(document, "group", violations)
        .into_iter()
        .filter_map(|group| {
            let id = group.get("id").and_then(Item::as_str);
            match id {
                Some(id) => missing_text(group, id, &["title"], violations),
                None => violations.push("a group gives no id".to_owned()),
            }
            id
        })
        .collect::<BTreeSet<_>>();
    let findings = read_findings(document, violations);
    let mut marked = BTreeSet::new();
    let items = tables_of(document, "table", violations)
        .into_iter()
        .flat_map(|table| table_items(table, &groups, &findings, &mut marked, violations))
        .collect();
    for finding in &findings {
        finding_violations(finding, &marked, violations);
    }
    items
}

/// The tables of the array of tables `key` names, or none with the reason
/// recorded in `violations`.
fn tables_of<'a>(document: &'a DocumentMut, key: &str, violations: &mut Vec<String>) -> Vec<&'a Table> {
    let Some(tables) = document.get(key).and_then(Item::as_array_of_tables) else {
        violations.push(format!("has no [[{key}]]"));
        return Vec::new();
    };
    tables.iter().collect()
}

/// The corrections and remarks with an id and a known kind.
fn read_findings<'a>(document: &'a DocumentMut, violations: &mut Vec<String>) -> Vec<Finding<'a>> {
    tables_of(document, "correction", violations)
        .into_iter()
        .filter_map(|table| {
            let Some(id) = table.get("id").and_then(Item::as_str) else {
                violations.push("a correction or remark gives no id".to_owned());
                return None;
            };
            let Some(kind) = table.get("kind").and_then(Item::as_str).and_then(|kind| FindingKind::from_str(kind).ok()) else {
                violations.push(format!("{id}: kind is neither correction nor remark"));
                return None;
            };
            Some(Finding { id, kind, table })
        })
        .collect()
}

/// The items of `table`, with the id of every correction or remark an item
/// marks recorded in `marked`.
fn table_items<'a>(
    table: &'a Table,
    groups: &BTreeSet<&str>,
    findings: &[Finding<'_>],
    marked: &mut BTreeSet<&'a str>,
    violations: &mut Vec<String>,
) -> Vec<PublishedItem> {
    let Some(id) = table.get("id").and_then(Item::as_str) else {
        violations.push("a table gives no id".to_owned());
        return Vec::new();
    };
    unknown_keys(table, id, &TABLE_KEYS, violations);
    missing_text(table, id, &["group", "title"], violations);
    if let Some(group) = table.get("group").and_then(Item::as_str)
        && !groups.contains(group)
    {
        violations.push(format!("{id}: names the group {group}, which the pro forma does not list"));
    }
    let Some(items) = table.get("items").and_then(Item::as_array) else {
        violations.push(format!("{id}: lists no items"));
        return Vec::new();
    };
    items
        .iter()
        .zip(1_i64..)
        .filter_map(|(item, position)| {
            let Some(item) = item.as_inline_table() else {
                violations.push(format!("{id}: item {position} is no table"));
                return None;
            };
            Some(published_item(id, item, position, findings, marked, violations))
        })
        .collect()
}

/// The item `item` of the table `table` at `position`, counted from 1.
///
/// TS 104 187 clause 4 keeps the published numbering and order of the items,
/// so an item's number is its position.
fn published_item<'a>(
    table: &str,
    item: &'a InlineTable,
    position: i64,
    findings: &[Finding<'_>],
    marked: &mut BTreeSet<&'a str>,
    violations: &mut Vec<String>,
) -> PublishedItem {
    let number = item.get("n").and_then(Value::as_integer);
    let reference = format!("{table}/{}", number.unwrap_or(position));
    if number != Some(position) {
        violations.push(format!("{reference}: items are numbered 1, 2, 3 in published order"));
    }
    unknown_keys(item, &reference, &ITEM_KEYS, violations);
    missing_text(item, &reference, &["feature", "clauses", "mnemonic"], violations);
    let subfeature = item.get("subfeature");
    if subfeature.is_some_and(|subfeature| subfeature.as_str().is_none_or(|method| !HTTP_METHODS.contains(&method))) {
        violations.push(format!("{reference}: the subfeature is no HTTP method"));
    }
    let marks = marks_of(item, &reference, violations);
    let mut corrected = false;
    for mark in marks {
        match findings.iter().find(|finding| finding.id == mark) {
            Some(finding) => {
                marked.insert(mark);
                corrected |= finding.kind == FindingKind::Correction;
            }
            None => violations.push(format!("{reference}: marks {mark}, which is no correction or remark")),
        }
    }
    let published = item.get("published_clauses");
    match (corrected, published) {
        (true, None) => violations.push(format!(
            "{reference}: a correction marks the item, which keeps the published Clauses in published_clauses"
        )),
        (false, Some(_)) => violations.push(format!("{reference}: gives published_clauses, which only an item a correction marks keeps")),
        (true, Some(published)) if published.as_str() == item.get("clauses").and_then(Value::as_str) => {
            violations.push(format!("{reference}: published_clauses repeats clauses"));
        }
        (true, Some(_)) | (false, None) => {}
    }
    let feature = item.get("feature").and_then(Value::as_str).unwrap_or_default();
    PublishedItem {
        name: match subfeature.and_then(Value::as_str) {
            Some(method) => format!("{feature} {method}"),
            None => feature.to_owned(),
        },
        reference,
    }
}

/// The ids `item` marks, or none with the reason recorded in `violations`.
fn marks_of<'a>(item: &'a InlineTable, reference: &str, violations: &mut Vec<String>) -> Vec<&'a str> {
    let Some(marks) = item.get("marks") else {
        return Vec::new();
    };
    let Some(marks) = marks.as_array().and_then(|marks| marks.iter().map(Value::as_str).collect::<Option<Vec<_>>>()) else {
        violations.push(format!("{reference}: marks are not a list of ids"));
        return Vec::new();
    };
    marks
}

/// Record in `violations` how `finding` departs from its kind's shape, with
/// `marked` the ids some item marks.
fn finding_violations(finding: &Finding<'_>, marked: &BTreeSet<&str>, violations: &mut Vec<String>) {
    let Finding { id, kind, table } = finding;
    let has = |key: &str| table.contains_key(key);
    unknown_keys(*table, id, &FINDING_KEYS, violations);
    missing_text(*table, id, &["title", "applies_to"], violations);
    match kind {
        FindingKind::Remark => {
            if !(has("observation") && has("handling")) || has("published") {
                violations.push(format!("{id}: a remark gives an observation and a handling, and no published text"));
            }
        }
        FindingKind::Correction => {
            let records_handling = (has("published") || has("observation")) && has("handling");
            if records_handling == marked.contains(id) {
                violations.push(format!(
                    "{id}: a correction either records a handling, beside the published text or an observation, or corrects the Clauses of the items that mark it"
                ));
            }
            if !has("reason") {
                violations.push(format!("{id}: a correction gives its reason"));
            }
        }
    }
}
