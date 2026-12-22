//! Reading the aggregated representation of a Temporal Evolution a peer
//! answered with (ETSI GS CIM 009 clauses 4.5.19 and 5.7.4.4).
//!
//! An aggregated attribute names its family in `type`, its `datasetId`, and for
//! every requested method one array of `[value, start, end]` triples, nested
//! one map key per grouping term under the grouped extension. The aggregates
//! are read as the peer computed them: two aggregates of one period are no
//! aggregate of their union, so nothing here combines them.
//!
//! Clause 4.5.0 rules null out as a value, so a triple holding one says that the
//! peer obtained no value for the period, as a peer leaving the triple out does:
//! the triple is dropped and the rest of the answer read. The period it names
//! is still one the attribute was aggregated over.

use crate::{
    attribute::member_value_reading::present_member,
    compact_member::decoded,
    entity_type::EntityTypeValue,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    temporal::{
        aggregated_entity::{AggregateValue, AggregatedAttribute, AggregatedTemporalEntity, AggregatedTriple, AggregatedValues, MethodAggregate},
        aggregation_row::GroupKeyValue,
        period_bounds::PeriodBounds,
    },
};
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    time::date_time::NgsiLdDateTime,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword, ngsi_ld_null::is_ngsi_ld_null};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use std::{collections::BTreeSet, str::FromStr};
use strum::ParseError;
use thiserror::Error;

/// What is wrong with an aggregated attribute.
#[derive(Debug, Error)]
pub enum AggregateRefusal {
    /// A member beside `type` and `datasetId` names no aggregation method; the
    /// refusal locates the member.
    #[error("the member names no aggregation method: {0}")]
    UnknownMethod(#[source] ParseError),
    /// An aggregate is neither an array of triples nor a map of them.
    #[error("an aggregate is an array of [value, start, end] triples, or a map of them")]
    NotAnAggregate,
    /// A triple is not an array of three elements.
    #[error("an aggregate triple is an array of the value, the start and the end of its period")]
    NotATriple,
    /// The value of a triple is no JSON null, number, string or boolean.
    #[error("the value of an aggregate is a JSON null, number, string or boolean")]
    ValueShape,
    /// The start or the end of a period is no RFC 3339 instant.
    #[error("the bounds of a period are RFC 3339 instants or null")]
    Instant,
    /// An aggregated attribute names no family.
    #[error("an aggregated attribute names its family in `type`")]
    MissingFamily,
    /// An aggregated attribute holds no aggregate: it is no more an aggregate
    /// than the instance of an attribute that lacks its value.
    #[error("an aggregated attribute holds the aggregates of at least one method")]
    NoMethod,
    /// An aggregated attribute is no JSON object.
    #[error("an aggregated attribute is a JSON object")]
    NotAnObject,
}

impl AggregatedTemporalEntity {
    /// The aggregated entity a compact node is.
    ///
    /// # Errors
    ///
    /// Returns [`NodeReadError::Refused`] for a node that is no entity, one
    /// without `id` or `type`, or an attribute that holds no aggregate the
    /// representation defines.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N) -> Result<AggregatedTemporalEntity, NodeReadError> {
        let NodeShape::Object(members) = node.shape() else {
            return Err(NodeRefusal::NotAnObject.into());
        };
        let mut id: Option<Identifier> = None;
        let mut type_: Option<EntityTypeValue> = None;
        let mut attrs: IndexMap<AttributeName, Vec<AggregatedAttribute>> = IndexMap::new();
        for (name, member) in members {
            let at = |error: NodeReadError| error.within_member(&name);
            match name.as_ref() {
                keyword::CONTEXT => {}
                keyword::ID_ALIAS => id = Some(required(member, RefusedMember::Id).map_err(at)?),
                keyword::TYPE_ALIAS => type_ = Some(required(member, RefusedMember::Type).map_err(at)?),
                attribute => {
                    let attribute_name = AttributeName::from_str(attribute).map_err(|source| at(NodeRefusal::AttributeName(source).into()))?;
                    attrs.insert(attribute_name, attribute_instances(member).map_err(at)?);
                }
            }
        }
        Ok(AggregatedTemporalEntity {
            id: id.ok_or(NodeRefusal::Missing { member: RefusedMember::Id })?,
            type_: type_.ok_or(NodeRefusal::Missing { member: RefusedMember::Type })?,
            attrs,
        })
    }
}

/// Read a member the entity requires.
fn required<'n, T: DeserializeOwned, N: CompactNode<'n>>(node: N, member: RefusedMember) -> Result<T, NodeReadError> {
    decoded(node).map_err(|source| NodeRefusal::Member { member, source }.into())
}

/// The aggregated instances of one attribute: one object, or an array of them.
fn attribute_instances<'n, N: CompactNode<'n>>(node: N) -> Result<Vec<AggregatedAttribute>, NodeReadError> {
    match node.shape() {
        NodeShape::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| aggregated_attribute(item).map_err(|error| error.within_element(index)))
            .collect(),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
            Ok(vec![aggregated_attribute(node)?])
        }
    }
}

/// One aggregated attribute instance.
fn aggregated_attribute<'n, N: CompactNode<'n>>(node: N) -> Result<AggregatedAttribute, NodeReadError> {
    let NodeShape::Object(members) = node.shape() else {
        return Err(NodeRefusal::Aggregate(AggregateRefusal::NotAnObject).into());
    };
    let mut family: Option<AttributeType> = None;
    let mut dataset_id: Option<Identifier> = None;
    let mut periods = BTreeSet::new();
    let mut aggregates = Vec::new();
    for (name, member) in members {
        let at = |error: NodeReadError| error.within_member(&name);
        match name.as_ref() {
            keyword::TYPE_ALIAS => family = Some(required(member, RefusedMember::Type).map_err(at)?),
            compact_properties::DATASET_ID => {
                dataset_id = Some(present_member(member, RefusedMember::DatasetId).map_err(at)?);
            }
            method => {
                let method = AggrMethod::from_str(method).map_err(|source| at(NodeRefusal::Aggregate(AggregateRefusal::UnknownMethod(source)).into()))?;
                aggregates.push(MethodAggregate {
                    method,
                    values: aggregated_values(member, &mut periods).map_err(at)?,
                });
            }
        }
    }
    if aggregates.is_empty() {
        return Err(NodeRefusal::Aggregate(AggregateRefusal::NoMethod).into());
    }
    Ok(AggregatedAttribute {
        family: family.ok_or(NodeRefusal::Aggregate(AggregateRefusal::MissingFamily))?,
        dataset_id,
        periods,
        aggregates,
    })
}

/// What one method aggregates to: the triples, or the triples nested by group
/// key. Every period a triple names, one without a value included, joins
/// `periods`.
fn aggregated_values<'n, N: CompactNode<'n>>(node: N, periods: &mut BTreeSet<PeriodBounds>) -> Result<AggregatedValues, NodeReadError> {
    match node.shape() {
        NodeShape::Array(triples) => triples
            .into_iter()
            .enumerate()
            .filter_map(|(index, triple)| aggregated_triple(triple, periods).map_err(|error| error.within_element(index)).transpose())
            .collect::<Result<Vec<_>, _>>()
            .map(AggregatedValues::Triples),
        NodeShape::Object(groups) => {
            let mut grouped = IndexMap::with_capacity(groups.len());
            for (key, group) in groups {
                let nested = aggregated_values(group, periods).map_err(|error| error.within_member(&key))?;
                grouped.insert(group_key(&key), nested);
            }
            Ok(AggregatedValues::Grouped(grouped))
        }
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => {
            Err(NodeRefusal::Aggregate(AggregateRefusal::NotAnAggregate).into())
        }
    }
}

/// The group a map key names: the reserved keys of an absent and a Null value,
/// or the group value itself.
fn group_key(key: &str) -> GroupKeyValue {
    if key == keyword::NONE {
        GroupKeyValue::Absent
    } else if is_ngsi_ld_null(key) {
        GroupKeyValue::Null
    } else {
        GroupKeyValue::Value(key.to_owned())
    }
}

/// One `[value, start, end]` triple, whose period joins `periods`; `None` for
/// one without a value, or without one of the instants that bound its period.
fn aggregated_triple<'n, N: CompactNode<'n>>(node: N, periods: &mut BTreeSet<PeriodBounds>) -> Result<Option<AggregatedTriple>, NodeReadError> {
    let NodeShape::Array(elements) = node.shape() else {
        return Err(NodeRefusal::Aggregate(AggregateRefusal::NotATriple).into());
    };
    let [value, start, end] = <[N; 3]>::try_from(elements).map_err(|_| NodeRefusal::Aggregate(AggregateRefusal::NotATriple))?;
    let value = aggregate_value(value)?;
    let period = instant(start)?.zip(instant(end)?).map(|(start, end)| PeriodBounds { start, end });
    periods.extend(period);
    Ok(value.zip(period).map(|(value, period)| AggregatedTriple { value, period }))
}

/// The value of one period, or `None` for null.
fn aggregate_value<'n, N: CompactNode<'n>>(node: N) -> Result<Option<AggregateValue>, NodeReadError> {
    match node.shape() {
        NodeShape::Null => Ok(None),
        NodeShape::Boolean(flag) => Ok(Some(AggregateValue::Boolean(flag))),
        NodeShape::Number(text) => JsonNumber::from_str(&text)
            .map(|number| Some(AggregateValue::Number(number)))
            .map_err(|_| NodeRefusal::Aggregate(AggregateRefusal::ValueShape).into()),
        NodeShape::String(text) => Ok(Some(AggregateValue::Text(text.into_owned()))),
        NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => Err(NodeRefusal::Aggregate(AggregateRefusal::ValueShape).into()),
    }
}

/// The bound of a period: an instant, or null.
fn instant<'n, N: CompactNode<'n>>(node: N) -> Result<Option<DateTime<Utc>>, NodeReadError> {
    match node.shape() {
        NodeShape::Null => Ok(None),
        NodeShape::String(text) => text
            .parse::<NgsiLdDateTime>()
            .map(|parsed| Some(parsed.get()))
            .map_err(|_| NodeRefusal::Aggregate(AggregateRefusal::Instant).into()),
        NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => {
            Err(NodeRefusal::Aggregate(AggregateRefusal::Instant).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        aggregated_entity::{AggregateValue, AggregatedTemporalEntity, AggregatedTriple, AggregatedValues},
        aggregation_row::GroupKeyValue,
        period_bounds::PeriodBounds,
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, time::date_time::NgsiLdDateTime};
    use andromeda_ngsi_ld_number::JsonNumber;
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    fn read(document: &Value) -> AggregatedTemporalEntity {
        let raw = RawJson::validated(document.to_string()).expect("raw JSON");
        AggregatedTemporalEntity::from_node(raw.piece()).expect("an aggregated entity")
    }

    fn period(start: &str, end: &str) -> PeriodBounds {
        let instant = |raw: &str| raw.parse::<NgsiLdDateTime>().expect("a valid instant").get();
        PeriodBounds {
            start: instant(start),
            end: instant(end),
        }
    }

    /// The aggregate a peer wrote is read as the triples it holds.
    #[test]
    fn an_aggregated_answer_is_read_triple_by_triple() {
        let entity = read(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "weight": {"type": "Property", "datasetId": "urn:ngsi-ld:Dataset:a", "avg": [[2.5, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"]]}
        }));
        let attribute = &entity.attrs["weight"][0];
        assert_eq!(attribute.dataset_id.as_ref().map(ToString::to_string), Some("urn:ngsi-ld:Dataset:a".to_owned()));
        let AggregatedValues::Triples(triples) = &attribute.aggregates[0].values else {
            panic!("the answer is not grouped");
        };
        assert_eq!(triples.len(), 1);
        assert!(matches!(triples[0].value, AggregateValue::Number(_)));
        assert_eq!(triples[0].period, period("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"));
    }

    /// Clause 4.5.0 rules null out as a value, so an element holding one is no
    /// aggregate and the rest of the answer is read without it. The period such
    /// an element names is still one the peer aggregated; an element bounded by
    /// null names none.
    #[test]
    fn an_element_holding_null_is_dropped_and_its_period_kept() {
        let entity = read(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "weight": {
                "type": "Property",
                "stddev": [
                    [null, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"],
                    [2, "2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z"],
                    [3, "2026-01-01T02:00:00Z", null],
                    [null, null, null]
                ],
                "avg": [],
                "totalCount": {"KGM": [[null, "2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z"]]}
            }
        }));
        let attribute = &entity.attrs["weight"][0];
        let of = |method: AggrMethod| {
            let aggregate = attribute.aggregates.iter().find(|aggregate| aggregate.method == method);
            &aggregate.expect("a method the answer holds").values
        };
        let second = period("2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z");
        assert_eq!(
            *of(AggrMethod::StdDev),
            AggregatedValues::Triples(vec![AggregatedTriple {
                value: AggregateValue::Number(JsonNumber::from(2)),
                period: second,
            }])
        );
        assert_eq!(*of(AggrMethod::Avg), AggregatedValues::Triples(Vec::new()));
        assert_eq!(
            *of(AggrMethod::TotalCount),
            AggregatedValues::Grouped(IndexMap::from([(
                GroupKeyValue::Value("KGM".to_owned()),
                AggregatedValues::Triples(Vec::new())
            )]))
        );
        assert_eq!(
            attribute.periods.iter().copied().collect::<Vec<_>>(),
            vec![
                period("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"),
                second,
                period("2026-01-01T02:00:00Z", "2026-01-01T03:00:00Z"),
            ]
        );
    }

    /// The grouped extension nests the triples under one map key per term.
    #[test]
    fn a_grouped_answer_is_read_by_its_group_keys() {
        let entity = read(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "weight": {"type": "Property", "totalCount": {
                "KGM": [[2, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"]],
                "@none": [[1, "2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z"]]
            }}
        }));
        let AggregatedValues::Grouped(groups) = &entity.attrs["weight"][0].aggregates[0].values else {
            panic!("the answer is grouped");
        };
        assert_eq!(groups.len(), 2);
    }

    /// An attribute holding no aggregate is no aggregate.
    #[test]
    fn an_attribute_without_a_method_is_refused() {
        let raw = RawJson::validated(json!({"id": "urn:a", "type": "T", "w": {"type": "Property"}}).to_string()).expect("raw JSON");
        assert!(AggregatedTemporalEntity::from_node(raw.piece()).is_err());
    }

    /// A normalized instance is no aggregate: it names no method, so a peer's
    /// instance answer is never mistaken for one.
    #[test]
    fn a_member_naming_no_method_is_refused() {
        let raw = RawJson::validated(json!({"id": "urn:a", "type": "T", "w": {"type": "Property", "colour": "red"}}).to_string()).expect("raw JSON");
        assert!(AggregatedTemporalEntity::from_node(raw.piece()).is_err());
    }
}
