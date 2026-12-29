use crate::{
    reference::{
        ReferenceError,
        descriptor::configuration_descriptor,
        key_listing::{ReferenceEntry, key_listing},
        schema_node::{ChoiceRange, SchemaNode},
        template::configuration_template,
    },
    validate::{
        compound_rule::{Condition, TLS_LISTENERS},
        compound_rules,
        declared_rules,
        rule::Rule,
    },
};
use pretty_assertions::assert_eq;
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, ValueRef};
use std::collections::BTreeSet;

/// Every table header and key the template writes, set or commented out, as
/// dotted paths.
fn template_paths(template: &str) -> BTreeSet<String> {
    let mut table = String::new();
    let mut paths = BTreeSet::new();
    for line in template.lines().map(|line| line.strip_prefix("# ").unwrap_or(line)) {
        let header = line.trim_start_matches('[').trim_end_matches(']');
        if line.starts_with('[')
            && header
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || "_.".contains(character))
        {
            header.clone_into(&mut table);
            paths.insert(table.clone());
        } else if let Some((key, _)) = line.split_once(" = ")
            && key
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
        {
            paths.insert(format!("{table}.{key}"));
        }
    }
    paths
}

#[test]
fn the_template_contains_every_leaf_key_in_the_schema() -> Result<(), ReferenceError> {
    let written = template_paths(&configuration_template()?);
    let missing: Vec<String> = SchemaNode::configuration()?
        .leaf_paths("")
        .into_iter()
        .filter(|path| !written.contains(path))
        .collect();
    assert_eq!(missing, [] as [String; 0]);
    Ok(())
}

#[test]
fn no_generated_comment_carries_a_rustdoc_link_or_path() -> Result<(), ReferenceError> {
    let rustdoc: Vec<String> = configuration_template()?
        .lines()
        .filter(|line| line.starts_with('#') && (line.contains("](") || line.contains("Self::") || line.contains("[`")))
        .map(str::to_owned)
        .collect();
    assert_eq!(rustdoc, [] as [String; 0]);
    Ok(())
}

#[test]
fn every_table_and_key_carries_an_operator_description() -> Result<(), ReferenceError> {
    let undescribed: Vec<String> = key_listing()?
        .iter()
        .filter_map(|entry| match entry {
            ReferenceEntry::Table(table) => table.description.is_none().then(|| table.path.dotted()),
            ReferenceEntry::Key(key) => key.description.is_none().then(|| key.path.dotted()),
        })
        .collect();
    assert_eq!(undescribed, [] as [String; 0]);
    Ok(())
}

#[test]
fn a_key_not_set_by_default_is_commented_out_at_its_example() -> Result<(), ReferenceError> {
    let template = configuration_template()?;
    assert!(template.contains("\n# certificate = \"/etc/andromeda/tls/tls.crt\"\n"), "{template}");
    assert!(template.contains("\n# [database.pooler]\n"), "{template}");
    assert!(template.contains("\n# [[jsonld.preloaded_contexts]]\n"), "{template}");
    Ok(())
}

/// A rule names a key by its dotted path, so a path the file does not hold
/// would be a rule the descriptor lists under no key.
#[test]
fn every_rule_names_a_key_of_the_file() -> Result<(), ReferenceError> {
    let paths: BTreeSet<String> = key_listing()?
        .iter()
        .map(|entry| match entry {
            ReferenceEntry::Table(table) => table.path.dotted(),
            ReferenceEntry::Key(key) => key.path.dotted(),
        })
        .collect();
    let unknown: Vec<String> = declared_rules()
        .map(Rule::key)
        .chain(compound_rules().flat_map(|rule| rule.keys()))
        .chain(
            TLS_LISTENERS
                .iter()
                .flat_map(|listener| listener.iter())
                .filter_map(|condition| match condition {
                    Condition::Is { key, .. } | Condition::IsNot { key, .. } => Some(*key),
                    Condition::TlsListener => None,
                }),
        )
        .map(|key| key.to_string())
        .filter(|path| !paths.contains(path))
        .collect();
    assert_eq!(unknown, [] as [String; 0]);
    Ok(())
}

/// The descriptor is what a documentation site prints, so a table, key or
/// choice with no text, such as a value a macro generates, must not reach it.
#[test]
fn the_descriptor_leaves_nothing_undescribed() -> Result<(), ReferenceError> {
    let value = sonic_rs::to_value(&configuration_descriptor()?)?;
    let undescribed: Vec<String> = ["tables", "keys"]
        .into_iter()
        .flat_map(|list| value[list].as_array().into_iter().flatten())
        .flat_map(|item| {
            let path = item["path"].as_str().unwrap_or_default().to_owned();
            let own = item["description"].as_str().is_none_or(|text| text.trim().is_empty()).then(|| path.clone());
            let choices = item["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|choice| choice["description"].as_str().is_none_or(|text| text.trim().is_empty()))
                .map(move |choice| format!("{path} = {}", choice["value"]));
            own.into_iter().chain(choices).collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(undescribed, [] as [String; 0]);
    Ok(())
}

/// A non-zero count refuses zero by its type alone, so the descriptor and the
/// template list that floor as a limit beside the rules the validator runs.
#[test]
fn every_key_typed_above_zero_lists_the_floor() -> Result<(), ReferenceError> {
    let value = sonic_rs::to_value(&configuration_descriptor()?)?;
    let unlisted: Vec<String> = value["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|key| {
            key["type_name"]
                .as_str()
                .is_some_and(|name| name.starts_with("positive") || name.starts_with("non-zero"))
        })
        .filter(|key| !key["limits"].as_array().into_iter().flatten().any(|limit| limit["kind"] == "positive"))
        .map(|key| key["path"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(unlisted, [] as [String; 0]);
    let template = configuration_template()?;
    assert!(template.contains("# Must be above zero.\nmax_retained_files = 7\n"), "{template}");
    Ok(())
}

/// The template lists no choices for a key that also takes a value of another
/// shape, since "one of" would hide that value, so its description names each
/// keyword it takes.
#[test]
fn every_key_open_to_other_values_names_its_keywords_in_its_description() -> Result<(), ReferenceError> {
    let unnamed: Vec<String> = key_listing()?
        .iter()
        .filter_map(|entry| match entry {
            ReferenceEntry::Key(key) if key.choice_range == ChoiceRange::Open => Some(key),
            ReferenceEntry::Key(_) | ReferenceEntry::Table(_) => None,
        })
        .flat_map(|key| {
            let description = key.description.as_deref().unwrap_or_default();
            key.choices
                .iter()
                .filter(move |choice| !description.contains(&format!("`{}`", choice.value)))
                .map(move |choice| format!("{} = {}", key.path.dotted(), choice.value))
        })
        .collect();
    assert_eq!(unnamed, [] as [String; 0]);
    Ok(())
}

/// Every `key` and `other` member under `value`, as dotted paths, outside
/// the listener conditions a `tls-listener` condition spells out.
fn named_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value.as_ref() {
        ValueRef::Object(members) => members.iter().for_each(|(name, member)| match (name, member.as_str()) {
            ("key" | "other", Some(path)) => {
                keys.insert(path.to_owned());
            }
            ("any_of", _) => {}
            _ => named_keys(member, keys),
        }),
        ValueRef::Array(items) => items.iter().for_each(|item| named_keys(item, keys)),
        ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) => {}
    }
}

/// A tool reads which keys a rule involves from `keys`, so a key its
/// conditions or obligations name and `keys` leaves out would be a rule the
/// tool shows under too few keys. The keys of a TLS listener are named once,
/// in the listener conditions.
#[test]
fn the_descriptor_holds_every_compound_rule_with_every_key_it_names() -> Result<(), ReferenceError> {
    let value = sonic_rs::to_value(&configuration_descriptor()?)?;
    let rules = value["rules"].as_array().map_or_default(|rules| &**rules);
    assert_eq!(rules.len(), 17);
    for rule in rules {
        let listed: BTreeSet<String> = rule["keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect();
        let mut named = BTreeSet::new();
        named_keys(&rule["when"], &mut named);
        named_keys(&rule["then"], &mut named);
        assert_eq!(named, listed, "{}", rule["statement"]);
    }
    Ok(())
}

/// The bounds on the Context Source answers held at once, each a key marked by
/// itself.
const EXPERIMENTAL_KEYS: [&str; 2] = ["federation.forwarding.max_answers_in_flight", "federation.response_cache.max_size"];

/// HTTP/3 and every extension are experimental, so the descriptor marks their
/// tables and, through each table, its keys. The bounds on Context Source
/// answers held at once are experimental keys of stable tables. The
/// `extensions.mode` override that turns the extensions all off, and everything
/// else, is stable.
#[test]
fn the_descriptor_gives_every_table_and_key_its_stability() -> Result<(), ReferenceError> {
    let value = sonic_rs::to_value(&configuration_descriptor()?)?;
    let experimental = |path: &str| {
        path.split('.').take(2).collect::<Vec<_>>() == ["server", "http3"]
            || (path.starts_with("extensions.") && path != "extensions.mode")
            || EXPERIMENTAL_KEYS.contains(&path)
    };
    let misplaced: Vec<String> = ["tables", "keys"]
        .into_iter()
        .flat_map(|list| value[list].as_array().into_iter().flatten())
        .filter_map(|item| {
            let path = item["path"].as_str().unwrap_or_default();
            let expected = if experimental(path) { "experimental" } else { "stable" };
            (item["stability"] != expected).then(|| format!("{path} is {}", item["stability"]))
        })
        .collect();
    assert_eq!(misplaced, [] as [String; 0]);
    Ok(())
}

/// The note stands once for each marked table, directly above its header, and
/// not again above each key that takes the table's stability. A key marked by
/// itself carries the note in its own comment, above its limits.
#[test]
fn the_template_notes_each_experimental_table_and_key_once() -> Result<(), ReferenceError> {
    let template = configuration_template()?;
    let note = "# This is experimental, so it may change or go away in any release.";
    let lines: Vec<&str> = template.lines().collect();
    let noted: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == note)
        .filter_map(|(at, _)| {
            lines
                .iter()
                .skip(at + 1)
                .find(|line| !line.starts_with('#') || line.trim_start_matches("# ").starts_with('['))
                .map(|line| line.trim_start_matches("# "))
        })
        .collect();
    assert_eq!(
        noted,
        [
            "[server.http3]",
            "max_answers_in_flight = \"256 MiB\"",
            "max_size = \"256 MiB\"",
            "[extensions.cursor_pagination]",
            "[extensions.temporal_delete_by_query]",
            "[extensions.temporal_aggregation_grouping]",
            "[extensions.temporal_linked_retrieval]",
            "[extensions.purge_dataset_scope]",
            "[extensions.tenant_management]",
            "[extensions.near_distance_band]",
            "[extensions.accept_language]",
            "[extensions.q_target_languages]",
        ]
    );
    Ok(())
}
