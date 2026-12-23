//! Naming the groups a vocabulary term keys (temporal aggregation grouping
//! extension).
//!
//! The store groups by the IRI of a term, and only the request context knows the
//! term, so the groups are named here, before they become the members of a JSON
//! object. JSON-LD gives two IRIs two terms, but another value may read as the
//! term does. The two are then one member (RFC 8259 section 4): what either
//! aggregates in a period of its own stands beside the other. One period both
//! aggregate has to be aggregated over the instances of both, which two finished
//! aggregates are not, so the store groups those terms anew by their name.
//!
//! Without `aggrPeriodDuration` every aggregate is of the one whole-range period.
//! A window open at one end has the aggregates of each group start or end at an
//! instant of its own until the period is closed for the answer (clause 4.5.19.1),
//! so there the instants tell no two periods apart.

use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, reference::NgsiLdReference};
use andromeda_ngsi_ld_model::temporal::aggregation_row::{GroupKeyValue, TemporalAggregationRow};
use andromeda_ngsi_ld_query::temporal::{
    compiled::CompiledTemporalQuery,
    grouping::term_names::{TermName, TermNames},
};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// One group of one stream: its attribute, its dataset and its keys.
type Group<'r> = (&'r AttributeName, Option<&'r Identifier>, &'r [GroupKeyValue]);

/// The place of a row: its group, counted in the order the groups are first met,
/// and the start of its period, `None` where the range is the one period.
type Position = (usize, Option<DateTime<Utc>>);

/// What tells the periods one group is aggregated over apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupedPeriods {
    /// Nothing: the whole range is the one period.
    WholeRange,
    /// The start of each, which `aggrPeriodDuration` lays on one grid.
    OnTheGrid,
}

impl GroupedPeriods {
    /// What tells the period of `row` from the others of its group.
    const fn period_of(self, row: &TemporalAggregationRow) -> Option<DateTime<Utc>> {
        match self {
            GroupedPeriods::WholeRange => None,
            GroupedPeriods::OnTheGrid => Some(row.period.start),
        }
    }
}

/// The names the request context gives the groups of a read.
#[derive(Clone, Copy)]
pub struct GroupNaming<'c> {
    /// The names.
    names: &'c NameCompaction,
    /// What tells the periods of the read apart.
    periods: GroupedPeriods,
}

/// What naming the groups of one entity came to.
#[derive(Debug)]
pub enum NamedGroups {
    /// Every group has its name, and the rows of one group stand together in the
    /// order of their periods.
    Named(Vec<TemporalAggregationRow>),
    /// These terms read as another value of the same period does. The entity is
    /// aggregated again, each of them grouped by its name.
    ReadAlike(TermNames),
}

impl GroupNaming<'_> {
    /// The groups of the aggregates `compiled` asks for, under `names`.
    #[must_use]
    pub const fn of<'c>(names: &'c NameCompaction, compiled: &CompiledTemporalQuery) -> GroupNaming<'c> {
        GroupNaming {
            names,
            periods: match compiled.representation.aggr_period_duration {
                Some(_) => GroupedPeriods::OnTheGrid,
                None => GroupedPeriods::WholeRange,
            },
        }
    }

    /// `rows` with every vocabulary term that keys a group named, or the terms
    /// that share their name with another group of one period.
    ///
    /// A read of an entity whose terms are grouped by the names this answered
    /// has none of them left to name, so reading again comes to an end.
    #[must_use]
    pub fn name(&self, mut rows: Vec<TemporalAggregationRow>) -> NamedGroups {
        let mut terms: HashMap<NgsiLdReference, String> = HashMap::new();
        for key in rows.iter_mut().flat_map(|row| &mut row.group_keys) {
            if let GroupKeyValue::Term(term) = key {
                // clone: each term is named once, for every row it keys
                let name = terms
                    .entry(term.clone())
                    .or_insert_with(|| self.names.compact_vocabulary_term(term.as_str()).to_string());
                *key = GroupKeyValue::Value(name.clone());
            }
        }
        if terms.is_empty() {
            return NamedGroups::Named(rows);
        }
        let GroupPositions { positions, taken_twice } = GroupPositions::of(&rows, self.periods);
        let alike: TermNames = terms
            .into_iter()
            .filter(|(_, name)| taken_twice.contains(name.as_str()))
            .map(|(term, name)| TermName { term, name })
            .collect();
        if !alike.is_empty() {
            return NamedGroups::ReadAlike(alike);
        }
        let mut placed: Vec<(Position, TemporalAggregationRow)> = positions.into_iter().zip(rows).collect();
        placed.sort_by_key(|(position, _)| *position);
        NamedGroups::Named(placed.into_iter().map(|(_, row)| row).collect())
    }
}

/// Where the rows of one entity stand once their groups are named.
struct GroupPositions<'r> {
    /// The place of each row.
    positions: Vec<Position>,
    /// The keys of every row whose place another row has already.
    taken_twice: HashSet<&'r str>,
}

impl GroupPositions<'_> {
    /// The places of `rows`, whose periods `periods` tells apart.
    fn of(rows: &[TemporalAggregationRow], periods: GroupedPeriods) -> GroupPositions<'_> {
        let mut groups: HashMap<Group<'_>, usize> = HashMap::new();
        let mut taken = HashSet::with_capacity(rows.len());
        let mut taken_twice = HashSet::new();
        let positions = rows
            .iter()
            .map(|row| {
                let next = groups.len();
                let group = *groups.entry((&row.attribute_name, row.dataset_id.as_ref(), &row.group_keys)).or_insert(next);
                let position = (group, periods.period_of(row));
                if !taken.insert(position) {
                    taken_twice.extend(row.group_keys.iter().map(GroupKeyValue::as_map_key));
                }
                position
            })
            .collect();
        GroupPositions { positions, taken_twice }
    }
}

#[cfg(test)]
mod tests {
    use crate::group_naming::{GroupNaming, GroupedPeriods, NamedGroups};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
    use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
    use andromeda_ngsi_ld_model::temporal::{
        StreamExtent,
        aggregation_row::{GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
    };
    use andromeda_ngsi_ld_query::temporal::grouping::term_names::TermName;
    use chrono::Timelike;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    const NORTH: &str = "https://example.com/zones/north";

    /// An IRI the context gives no term.
    const SOUTH: &str = "https://example.com/zones/south";

    /// The names a context gives that spells [`NORTH`] `north`.
    async fn names() -> NameCompaction {
        let terms = json!({"north": NORTH, "typed": {"@id": SOUTH, "@type": "http://www.w3.org/2001/XMLSchema#string"}});
        let context = ContextSpec::from_body(JsonLiteral::admit(&terms.to_string()).expect("an admissible literal"));
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let compactor = engine.compactor(&context);
        NameCompaction::new(compactor.processed_context().await.expect("the context resolves"))
    }

    /// The naming of the groups of periods laid on a grid.
    const fn on_a_grid(names: &NameCompaction) -> GroupNaming<'_> {
        GroupNaming {
            names,
            periods: GroupedPeriods::OnTheGrid,
        }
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

    /// The key and the period of each row `naming` names.
    fn named(naming: GroupNaming<'_>, rows: Vec<TemporalAggregationRow>) -> Vec<(String, u32)> {
        let NamedGroups::Named(rows) = naming.name(rows) else {
            panic!("no group is aggregated twice in one period");
        };
        rows.iter()
            .map(|row| (row.group_keys[0].as_map_key().to_owned(), row.period.start.hour()))
            .collect()
    }

    /// The expected keys and periods, owned as [`named`] answers them.
    fn expected<const N: usize>(rows: [(&str, u32); N]) -> [(String, u32); N] {
        rows.map(|(key, hour)| (key.to_owned(), hour))
    }

    /// A term no value is spelled by leaves its IRI, as a read of the value does.
    #[tokio::test]
    async fn a_term_is_named_by_the_request_context() {
        let context = names().await;
        let rows = vec![row(term(NORTH), 8), row(term(SOUTH), 8), row(value("east"), 8), row(GroupKeyValue::Absent, 8)];
        assert_eq!(
            named(on_a_grid(&context), rows),
            expected([("north", 8), (SOUTH, 8), ("east", 8), ("@none", 8)])
        );
    }

    /// RFC 8259 section 4: a String reading as the term is in its group.
    #[tokio::test]
    async fn a_value_reading_as_a_term_in_another_period_shares_its_group() {
        let context = names().await;
        let apart = vec![row(term(NORTH), 9), row(value("east"), 8), row(value("north"), 8), row(value("north"), 10)];
        assert_eq!(
            named(on_a_grid(&context), apart),
            expected([("north", 8), ("north", 9), ("north", 10), ("east", 8)])
        );
    }

    /// Two aggregates of one period are none of their union, so the terms the
    /// period has twice are grouped by their name: by the term the context gives
    /// an IRI, and by the IRI where it gives none. A term with a group of its own
    /// is not among them.
    #[tokio::test]
    async fn a_term_reading_as_another_value_of_its_period_is_grouped_by_its_name() {
        let context = names().await;
        for (iri, name, other) in [(NORTH, "north", SOUTH), (SOUTH, SOUTH, NORTH)] {
            let rows = vec![row(term(iri), 8), row(term(other), 8), row(value(name), 8)];
            let NamedGroups::ReadAlike(alike) = on_a_grid(&context).name(rows) else {
                panic!("two groups of one period read as {name}");
            };
            let grouped = TermName {
                term: iri.parse().expect("a name"),
                name: name.to_owned(),
            };
            assert_eq!(alike.into_iter().collect::<Vec<_>>(), [grouped]);
        }
    }

    /// Clause 4.5.19.1: a window without a start has each group start at its own
    /// earliest instance until the one range is closed, and the two groups are of
    /// that range all the same.
    #[tokio::test]
    async fn two_groups_of_the_whole_range_are_of_one_period_wherever_each_starts() {
        let context = names().await;
        let naming = GroupNaming {
            names: &context,
            periods: GroupedPeriods::WholeRange,
        };
        let NamedGroups::ReadAlike(alike) = naming.name(vec![row(value(SOUTH), 7), row(term(SOUTH), 11)]) else {
            panic!("the range is one period");
        };
        assert_eq!(alike.into_iter().map(|named| named.name).collect::<Vec<_>>(), [SOUTH]);
        let apart = vec![row(value("north"), 7), row(term(SOUTH), 11)];
        assert_eq!(named(naming, apart), expected([("north", 7), (SOUTH, 11)]));
    }
}
