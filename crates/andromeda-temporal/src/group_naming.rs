//! Naming the groups a vocabulary term keys (temporal aggregation grouping
//! extension).
//!
//! The store groups by the IRI of a term, and only the request context knows the
//! term, so the groups are named here, before they become the members of a JSON
//! object. JSON-LD gives two IRIs two terms, but another value may read as the
//! term does. The two are then one member (RFC 8259 section 4): what either
//! aggregates in a period of its own stands beside the other, and one period
//! both aggregate is refused, since two aggregates are none of their union.

use crate::temporal_validation_reason::TemporalValidationReason;
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, reference::NgsiLdReference};
use andromeda_ngsi_ld_model::temporal::aggregation_row::{GroupKeyValue, TemporalAggregationRow};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// One group of one stream: its attribute, its dataset and its keys.
type Group<'r> = (&'r AttributeName, Option<&'r Identifier>, &'r [GroupKeyValue]);

/// `rows` with every vocabulary term that keys a group named as `names` does,
/// the rows of one group together in the order of their periods.
///
/// # Errors
///
/// Returns [`TemporalValidationReason::AmbiguousGroupKey`] when two groups that
/// aggregate one period come to one name.
pub(crate) fn with_named_terms(mut rows: Vec<TemporalAggregationRow>, names: &NameCompaction) -> Result<Vec<TemporalAggregationRow>, TemporalValidationReason> {
    let mut terms: HashMap<NgsiLdReference, String> = HashMap::new();
    for key in rows.iter_mut().flat_map(|row| &mut row.group_keys) {
        if let GroupKeyValue::Term(term) = key {
            // clone: each term is named once, for every row it keys
            let name = terms
                .entry(term.clone())
                .or_insert_with(|| names.compact_vocabulary_term(term.as_str()).to_string());
            *key = GroupKeyValue::Value(name.clone());
        }
    }
    if terms.is_empty() {
        return Ok(rows);
    }
    let positions = positions_of(&rows)?;
    let mut placed: Vec<((usize, DateTime<Utc>), TemporalAggregationRow)> = positions.into_iter().zip(rows).collect();
    placed.sort_by_key(|(position, _)| *position);
    Ok(placed.into_iter().map(|(_, row)| row).collect())
}

/// Where each of `rows` stands: its group, counted in the order the groups are
/// first met, and its period.
///
/// # Errors
///
/// As for [`with_named_terms`].
fn positions_of(rows: &[TemporalAggregationRow]) -> Result<Vec<(usize, DateTime<Utc>)>, TemporalValidationReason> {
    let mut groups: HashMap<Group<'_>, usize> = HashMap::new();
    let mut taken = HashSet::with_capacity(rows.len());
    rows.iter()
        .map(|row| {
            let next = groups.len();
            let group = *groups.entry((&row.attribute_name, row.dataset_id.as_ref(), &row.group_keys)).or_insert(next);
            let position = (group, row.period.start);
            if taken.insert(position) {
                Ok(position)
            } else {
                Err(TemporalValidationReason::AmbiguousGroupKey {
                    attribute: row.attribute_name.clone(), // clone: the refusal outlives the rows
                    keys: row.group_keys.clone(),
                })
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{group_naming::with_named_terms, temporal_validation_reason::TemporalValidationReason};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
    use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
    use andromeda_ngsi_ld_model::temporal::{
        StreamExtent,
        aggregation_row::{GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
    };
    use chrono::Timelike;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    const NORTH: &str = "https://example.com/zones/north";

    /// The names a context gives that spells [`NORTH`] `north`.
    async fn names() -> NameCompaction {
        let terms = json!({"north": NORTH, "typed": {"@id": "https://example.com/zones/south", "@type": "http://www.w3.org/2001/XMLSchema#string"}});
        let context = ContextSpec::from_body(JsonLiteral::admit(&terms.to_string()).expect("an admissible literal"));
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let compactor = engine.compactor(&context);
        NameCompaction::new(compactor.processed_context().await.expect("the context resolves"))
    }

    fn term(iri: &str) -> GroupKeyValue {
        GroupKeyValue::Term(iri.parse().expect("a name"))
    }

    fn value(text: &str) -> GroupKeyValue {
        GroupKeyValue::Value(text.to_owned())
    }

    /// The row of the group `key` over the hour from `hour` on.
    fn row(key: GroupKeyValue, hour: u32) -> TemporalAggregationRow {
        let at = |hour: u32| format!("2026-11-06T{hour:02}:00:00Z").parse().expect("a valid instant");
        TemporalAggregationRow {
            attribute_name: "https://example.com/speed".parse().expect("an attribute name"),
            attribute_type: AttributeType::Property,
            dataset_id: None,
            period: PeriodBounds {
                start: at(hour),
                end: at(hour + 1),
            },
            avg: None,
            min: None,
            max: None,
            sum: None,
            sumsq: None,
            stddev: None,
            total_count: Some(1),
            distinct_count: None,
            group_keys: vec![key],
            stream_extent: StreamExtent::Whole,
        }
    }

    fn keys(rows: &[TemporalAggregationRow]) -> Vec<(&str, u32)> {
        rows.iter().map(|row| (row.group_keys[0].as_map_key(), row.period.start.hour())).collect()
    }

    /// A term no value is spelled by leaves its IRI, as a read of the value does.
    #[tokio::test]
    async fn a_term_is_named_by_the_request_context() {
        let context = names().await;
        let south = "https://example.com/zones/south";
        let rows = vec![row(term(NORTH), 8), row(term(south), 8), row(value("east"), 8), row(GroupKeyValue::Absent, 8)];
        let named = with_named_terms(rows, &context).expect("no name is taken twice");
        assert_eq!(keys(&named), [("north", 8), (south, 8), ("east", 8), ("@none", 8)]);
    }

    /// RFC 8259 section 4: a String reading as the term is in its group, and
    /// the two aggregates of one period are none of their union.
    #[tokio::test]
    async fn a_value_reading_as_a_term_shares_its_group_but_no_period() {
        let context = names().await;
        let apart = vec![row(term(NORTH), 9), row(value("east"), 8), row(value("north"), 8), row(value("north"), 10)];
        let named = with_named_terms(apart, &context).expect("no period is aggregated twice");
        assert_eq!(keys(&named), [("north", 8), ("north", 9), ("north", 10), ("east", 8)]);

        let error = with_named_terms(vec![row(term(NORTH), 8), row(value("north"), 8)], &context).expect_err("one period, two aggregates");
        assert!(
            matches!(&error, TemporalValidationReason::AmbiguousGroupKey { keys, .. } if *keys == [value("north")]),
            "{error:?}"
        );
    }
}
