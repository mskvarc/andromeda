//! The manifest half of the gate: which dependencies and features a manifest
//! may declare for JSON.

use crate::json_library::forbidden::{CRATES_WITH_BANNED_DEFAULTS, FEATURE_BANS, FORBIDDEN_LIBRARY, SONIC_RS, SONIC_RS_TEST_FEATURES, TEST_SUITE_MANIFEST};
use std::{collections::BTreeMap, ops::Range};
use toml_edit::{Document, Item, TableLike};

/// The dependency tables of a manifest where a crate used for tests only lives.
const TEST_ONLY_TABLE: &str = "dev-dependencies";

/// The dependency tables a crate manifest declares.
const DEPENDENCY_TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Whether a dependency table is read by tests only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Audience {
    /// Production or build code reads it.
    Production,
    /// Only tests read it.
    TestsOnly,
}

/// One dependency table of a manifest, with the name it goes by in a report.
struct DependencyTable<'document> {
    /// The table's name as Cargo spells it (`target.'cfg(unix)'.dependencies`).
    name: String,
    /// Who reads what the table declares.
    audience: Audience,
    /// The entries.
    entries: &'document dyn TableLike,
}

/// The violations in the manifest `text` at the workspace-relative `path`, as
/// `path:line: message`, in source order.
pub(super) fn manifest_violations(path: &str, text: &str) -> Vec<String> {
    let document = match Document::parse(text) {
        Ok(document) => document,
        Err(error) => return vec![format!("{path}:1: does not parse as TOML: {error}")],
    };
    let suite = path == TEST_SUITE_MANIFEST;
    let tables = dependency_tables(document.as_table(), suite);
    let packages: BTreeMap<&str, &str> = tables
        .iter()
        .flat_map(|table| table.entries.iter().map(|(key, item)| (key, crate_name(key, item))))
        .collect();
    let mut violations: Vec<(usize, String)> = tables
        .iter()
        .flat_map(|table| {
            table
                .entries
                .iter()
                .flat_map(|(key, item)| entry_violations(text, table, key, item))
                .collect::<Vec<_>>()
        })
        .collect();
    if let Some(features) = document.as_table().get("features").and_then(Item::as_table_like) {
        violations.extend(feature_table_violations(text, features, &packages));
    }
    violations.sort();
    violations.into_iter().map(|(line, message)| format!("{path}:{line}: {message}")).collect()
}

/// The dependency tables of a manifest: its own, the target-specific ones, the
/// workspace's, and the patch tables.
fn dependency_tables(root: &dyn TableLike, suite: bool) -> Vec<DependencyTable<'_>> {
    let audience_of = |kind: &str| {
        if suite || kind == TEST_ONLY_TABLE {
            Audience::TestsOnly
        } else {
            Audience::Production
        }
    };
    let mut tables = Vec::new();
    for kind in DEPENDENCY_TABLES {
        if let Some(entries) = root.get(kind).and_then(Item::as_table_like) {
            tables.push(DependencyTable {
                name: kind.to_owned(),
                audience: audience_of(kind),
                entries,
            });
        }
    }
    if let Some(entries) = root
        .get("workspace")
        .and_then(Item::as_table_like)
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(Item::as_table_like)
    {
        tables.push(DependencyTable {
            name: "workspace.dependencies".to_owned(),
            audience: audience_of("workspace.dependencies"),
            entries,
        });
    }
    for (target, item) in root.get("target").and_then(Item::as_table_like).into_iter().flat_map(TableLike::iter) {
        for kind in DEPENDENCY_TABLES {
            if let Some(entries) = item
                .as_table_like()
                .and_then(|target_table| target_table.get(kind))
                .and_then(Item::as_table_like)
            {
                tables.push(DependencyTable {
                    name: format!("target.{target}.{kind}"),
                    audience: audience_of(kind),
                    entries,
                });
            }
        }
    }
    for (registry, item) in root.get("patch").and_then(Item::as_table_like).into_iter().flat_map(TableLike::iter) {
        if let Some(entries) = item.as_table_like() {
            tables.push(DependencyTable {
                name: format!("patch.{registry}"),
                audience: Audience::Production,
                entries,
            });
        }
    }
    tables
}

/// The crate a dependency entry resolves to: its `package` rename when it has
/// one, else the key it is declared under.
fn crate_name<'a>(key: &'a str, item: &'a Item) -> &'a str {
    item.as_table_like()
        .and_then(|entry| entry.get("package"))
        .and_then(Item::as_str)
        .unwrap_or(key)
}

/// The features a dependency entry enables, with the `default-features`
/// switch it sets.
fn enabled_features(item: &Item) -> Vec<&str> {
    item.as_table_like()
        .and_then(|entry| entry.get("features"))
        .and_then(Item::as_array)
        .into_iter()
        .flatten()
        .filter_map(|feature| feature.as_str())
        .collect()
}

/// The violations of one dependency entry, each with its line.
fn entry_violations(text: &str, table: &DependencyTable<'_>, key: &str, item: &Item) -> Vec<(usize, String)> {
    let line = table
        .entries
        .get_key_value(key)
        .and_then(|(key, _)| key.span())
        .or_else(|| item.span())
        .map_or(1, |span| line_of(text, &span));
    let name = crate_name(key, item);
    let features = enabled_features(item);
    let mut violations = Vec::new();
    if key == FORBIDDEN_LIBRARY || name == FORBIDDEN_LIBRARY {
        violations.push((line, format!("[{}] declares {FORBIDDEN_LIBRARY}; JSON runs on {SONIC_RS}", table.name)));
    }
    for ban in FEATURE_BANS.iter().filter(|ban| ban.crates.include(name)) {
        if features.contains(&ban.feature) {
            violations.push((line, format!("[{}] enables the {} feature of {name}; {}", table.name, ban.feature, ban.reason)));
        }
    }
    if CRATES_WITH_BANNED_DEFAULTS.contains(&name) && !turns_default_features_off(item) {
        violations.push((
            line,
            format!(
                "[{}] declares {name} with its default features, which enable json; set default-features = false",
                table.name
            ),
        ));
    }
    if name == SONIC_RS {
        violations.extend(
            features
                .iter()
                .filter(|feature| !permitted_sonic_feature(table.audience, feature))
                .map(|feature| {
                    (
                        line,
                        format!(
                            "[{}] enables the {feature} feature of {SONIC_RS}; production tables enable none and test tables only {}",
                            table.name,
                            SONIC_RS_TEST_FEATURES.join(", ")
                        ),
                    )
                }),
        );
    }
    violations
}

/// Whether a sonic-rs feature may be enabled in a table read by `audience`.
fn permitted_sonic_feature(audience: Audience, feature: &str) -> bool {
    audience == Audience::TestsOnly && SONIC_RS_TEST_FEATURES.contains(&feature)
}

/// Whether a dependency entry sets `default-features = false`.
fn turns_default_features_off(item: &Item) -> bool {
    item.as_table_like()
        .and_then(|entry| entry.get("default-features").or_else(|| entry.get("default_features")))
        .and_then(Item::as_bool)
        == Some(false)
}

/// The violations of the `[features]` table: a feature of this crate that
/// forwards to a banned feature of a dependency (`reqwest/json`).
fn feature_table_violations(text: &str, features: &dyn TableLike, packages: &BTreeMap<&str, &str>) -> Vec<(usize, String)> {
    features
        .iter()
        .flat_map(|(own, item)| {
            let line = features
                .get_key_value(own)
                .and_then(|(key, _)| key.span())
                .map_or(1, |span| line_of(text, &span));
            item.as_array()
                .into_iter()
                .flatten()
                .filter_map(|forwarded| forwarded.as_str())
                .filter_map(|forwarded| forwarded.split_once('/'))
                .filter_map(|(dependency, feature)| {
                    let dependency = dependency.trim_start_matches("dep:").trim_end_matches('?');
                    let name = packages.get(dependency).copied().unwrap_or(dependency);
                    if name == SONIC_RS {
                        return Some((
                            line,
                            format!("[features] {own} enables the {feature} feature of {SONIC_RS}; a crate feature forwards none"),
                        ));
                    }
                    FEATURE_BANS
                        .iter()
                        .find(|ban| ban.crates.include(name) && ban.feature == feature)
                        .map(|ban| (line, format!("[features] {own} enables the {feature} feature of {name}; {}", ban.reason)))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The one-based line a byte span starts on.
fn line_of(text: &str, span: &Range<usize>) -> usize {
    text.as_bytes().iter().take(span.start).filter(|byte| **byte == b'\n').count() + 1
}
