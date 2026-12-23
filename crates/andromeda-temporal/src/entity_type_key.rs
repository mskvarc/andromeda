//! Naming the group a grouped aggregate keys by the type of its entity
//! (temporal aggregation grouping extension).
//!
//! The type is one for every instance of an entity, and an entity held in several
//! parts has the types every part names (clause 4.16), which the store that
//! aggregates one part does not know. So the group is named here, by what the
//! answer writes as the `type` of the entity. An entity of several types has a
//! list there, which names no group, as any other list does.

use crate::{error::TemporalError, temporal_validation_reason::TemporalValidationReason};
use andromeda_ngsi_ld_compaction::{aggregated_entity::compacted_types, name_compaction::NameCompaction};
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_ngsi_ld_model::{
    entity_type::EntityTypeValue,
    temporal::aggregation_row::{GroupKeyValue, TemporalAggregationRow},
};
use andromeda_ngsi_ld_query::temporal::grouping::{entity_member::EntityMember, group_key::GroupKey};

/// Name every group of `rows` keyed by the type of their entity, which is of
/// `entity_types`, under `names`. One no part names a type of was deleted since
/// it was selected, so its groups have the absent key.
///
/// # Errors
///
/// Returns [`TemporalValidationReason::StructuredGroupKey`] when a group is
/// keyed by the type of an entity of several.
pub(crate) fn name_entity_type(rows: &mut [TemporalAggregationRow], entity_types: &[EntityTypeName], names: &NameCompaction) -> Result<(), TemporalError> {
    let mut keyed = rows
        .iter_mut()
        .flat_map(|row| &mut row.group_keys)
        .filter(|key| **key == GroupKeyValue::EntityType)
        .peekable();
    if keyed.peek().is_none() {
        return Ok(());
    }
    let group = match compacted_types(entity_types, names) {
        EntityTypeValue::Single(name) => GroupKeyValue::Value(name.to_string()),
        EntityTypeValue::Multiple(none) if none.is_empty() => GroupKeyValue::Absent,
        EntityTypeValue::Multiple(_) => {
            return Err(TemporalError::Validation(TemporalValidationReason::StructuredGroupKey {
                key: Box::new(GroupKey::Member(EntityMember::Type)),
            }));
        }
    };
    // clone: each row owns the key it is grouped under
    keyed.for_each(|key| *key = group.clone());
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{entity_type_key::name_entity_type, error::TemporalError, temporal_validation_reason::TemporalValidationReason};
    use andromeda_json_literal::JsonLiteral;
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
    use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
    use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, entity_type_name::EntityTypeName};
    use andromeda_ngsi_ld_model::temporal::{
        StreamExtent,
        aggregation_row::{GroupKeyValue, TemporalAggregationRow},
        period_bounds::PeriodBounds,
    };
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    const VAN: &str = "https://example.com/Van";

    /// A type the context gives no term.
    const TRUCK: &str = "https://example.com/Truck";

    /// A type whose term is none the grammar of a type name admits.
    const CART: &str = "https://example.com/Cart";

    /// The names of a context that spells [`VAN`] `Van`.
    async fn names() -> NameCompaction {
        let context = ContextSpec::from_body(JsonLiteral::admit(&json!({"Van": VAN, "my cart": CART}).to_string()).expect("an admissible literal"));
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let compactor = engine.compactor(&context);
        NameCompaction::new(compactor.processed_context().await.expect("the context resolves"))
    }

    /// The row of the attribute `term`, recorded as `family`, under `keys`.
    fn row(term: &str, family: AttributeType, keys: Vec<GroupKeyValue>) -> TemporalAggregationRow {
        let at = |raw: &str| raw.parse().expect("a valid instant");
        TemporalAggregationRow {
            attribute_name: format!("https://example.com/{term}").parse().expect("an attribute name"),
            attribute_type: family,
            dataset_id: None,
            period: PeriodBounds {
                start: at("2026-11-06T08:00:00Z"),
                end: at("2026-11-06T09:00:00Z"),
            },
            avg: None,
            min: None,
            max: None,
            sum: None,
            sumsq: None,
            stddev: None,
            total_count: Some(1),
            distinct_count: None,
            group_keys: keys,
            stream_extent: StreamExtent::Whole,
        }
    }

    fn types(iris: &[&str]) -> Vec<EntityTypeName> {
        iris.iter().map(|iri| iri.parse().expect("a type name")).collect()
    }

    fn unit() -> GroupKeyValue {
        GroupKeyValue::Value("KGM".to_owned())
    }

    /// The keys of a Property and of a Relationship grouped by the type and by
    /// the unit, whose entity is of `entity_types`.
    async fn keys_of(entity_types: &[&str]) -> Result<Vec<Vec<GroupKeyValue>>, TemporalError> {
        let mut rows = [
            row("level", AttributeType::Property, vec![GroupKeyValue::EntityType, unit()]),
            row("near", AttributeType::Relationship, vec![GroupKeyValue::EntityType, unit()]),
        ];
        name_entity_type(&mut rows, &types(entity_types), &names().await)?;
        Ok(rows.into_iter().map(|row| row.group_keys).collect())
    }

    /// Clause 4.5.1: the `type` is that of the entity, whatever family its
    /// attributes are of, and is written as the answer writes it: by its IRI where
    /// the context gives it no term, or one that is no type name.
    #[tokio::test]
    async fn every_attribute_is_grouped_by_the_type_of_its_entity() {
        for (held, name) in [(VAN, "Van"), (TRUCK, TRUCK), (CART, CART)] {
            let keys = vec![GroupKeyValue::Value(name.to_owned()), unit()];
            assert_eq!(keys_of(&[held]).await.expect("one type"), vec![keys.clone(), keys]);
        }
        let absent = vec![GroupKeyValue::Absent, unit()];
        assert_eq!(keys_of(&[]).await.expect("no type"), vec![absent.clone(), absent]);
    }

    #[tokio::test]
    async fn an_entity_of_several_types_names_no_group() {
        let refused = keys_of(&[VAN, TRUCK]).await.expect_err("two types");
        assert!(
            matches!(&refused, TemporalError::Validation(TemporalValidationReason::StructuredGroupKey { key }) if key.to_string() == "type"),
            "{refused:?}"
        );
        assert!(refused.refuses_the_read());
    }

    /// The types of an entity matter to a grouping by them alone.
    #[tokio::test]
    async fn a_grouping_by_anything_else_is_left_as_it_is() {
        let mut rows = [row("level", AttributeType::Property, vec![unit()])];
        name_entity_type(&mut rows, &types(&[VAN, TRUCK]), &names().await).expect("the type keys nothing");
        assert_eq!(rows[0].group_keys, vec![unit()]);
    }
}
