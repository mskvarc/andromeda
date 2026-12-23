//! Decoding one grouped aggregation row's group-key values (the `aggrGroupBy` extension).
//!
//! Each grouping term contributes one [`GroupKeyValue`], in order. Most keys derive from data the row already carries, so only the bucket keys and those of a value or a Scope in effect read a projected `group_key_N` column. A key in effect is the text its group is answered under, so the texts `@none` and `urn:ngsi-ld:null` are the absent key and the NGSI-LD Null whatever put them there. The term of a `VocabProperty` is the exception: it is read as its IRI, which the request context names. The type of the entity is no fact of a row and is left to the service, which knows the types of every part.

use crate::{aggregation_row_decode::projected_column, error::TemporalStoreError, stored_aggregation_error::StoredAggregationError};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::rendering::instant_text};
use andromeda_ngsi_ld_model::temporal::aggregation_row::GroupKeyValue;
use andromeda_ngsi_ld_query::temporal::grouping::{
    bucket_term::BucketKind,
    compiled_grouping::{CompiledGroupKey, CompiledGrouping},
    entity_member::EntityMember,
    group_key::GroupKey,
};
use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::NULL_URI};
use andromeda_postgresql_temporal_query::{
    aggregation_group::ObservedUnits,
    aggregation_grouping::{group_key_column, group_key_form_column},
    group_key_form::GroupKeyForm,
};
use chrono::{DateTime, Utc};
use sqlx::{Row, postgres::PgRow};

/// Decode the ordered group-key values of one grouped aggregation row.
///
/// # Errors
///
/// Returns [`TemporalStoreError::StructuredGroupKey`] when no one text stands
/// for what is in effect, [`TemporalStoreError::Database`] when a projected
/// group-key column is present but unreadable, and
/// [`TemporalStoreError::StoredAggregation`] when a promoted `unitCode` group's
/// unit is not uniform or a column reads as nothing the statement projects.
pub(crate) fn decode_group_keys(
    row: &PgRow,
    grouping: &CompiledGrouping,
    entity_id: &Identifier,
    dataset_id: Option<&Identifier>,
    units: ObservedUnits,
) -> Result<Vec<GroupKeyValue>, TemporalStoreError> {
    let mut keys = Vec::with_capacity(grouping.keys().len());
    for (index, key) in grouping.keys().iter().enumerate() {
        let value = match key {
            CompiledGroupKey::Member(EntityMember::DatasetId) => optional_value(dataset_id.map(ToString::to_string)),
            CompiledGroupKey::Member(EntityMember::Id) => GroupKeyValue::Value(entity_id.to_string()),
            CompiledGroupKey::Member(EntityMember::Type) => GroupKeyValue::EntityType,
            CompiledGroupKey::Member(EntityMember::UnitCode) => unit_group_value(units)?,
            CompiledGroupKey::Member(EntityMember::Scope) => key_in_effect(row, index, || GroupKey::Member(EntityMember::Scope))?,
            // A row carrying no instant on the Temporal Property the bucket names
            // is keyed NULL, the absent key.
            CompiledGroupKey::Bucket(bucket) => match bucket.term.kind() {
                BucketKind::Calendar => optional_value(projected_column::<DateTime<Utc>>(row, &group_key_column(index))?.map(instant_text)),
                // A cyclic field (`date_part`) is a whole number (hour 0-23,
                // day-of-week 0-6, month 1-12) that renders as its integer.
                BucketKind::Cyclic => optional_value(projected_column::<f64>(row, &group_key_column(index))?.map(|field| format!("{field}"))),
            },
            // clone: the refusal outlives the query it names the key of
            CompiledGroupKey::Value(key) => key_in_effect(row, index, || GroupKey::Path(key.written.clone()))?,
        };
        keys.push(value);
    }
    Ok(keys)
}

/// The key the text and the form of term `index` stand for, `key` naming the
/// term where they stand for none.
///
/// # Errors
///
/// As for [`decode_group_keys`].
fn key_in_effect(row: &PgRow, index: usize, key: impl FnOnce() -> GroupKey) -> Result<GroupKeyValue, TemporalStoreError> {
    let text = projected_column::<String>(row, &group_key_column(index))?;
    match key_form(row.try_get(group_key_form_column(index).as_str())?)? {
        GroupKeyForm::Text => Ok(value_in_effect(text)),
        GroupKeyForm::Term => Ok(vocabulary_term(text)?),
        GroupKeyForm::Structured => Err(TemporalStoreError::StructuredGroupKey(Box::new(key()))),
    }
}

/// A present group value or the absent-key marker.
fn optional_value(value: Option<String>) -> GroupKeyValue {
    match value {
        Some(value) => GroupKeyValue::Value(value),
        None => GroupKeyValue::Absent,
    }
}

/// The key a value-in-effect column holding `text` stands for.
///
/// A value whose own text is a reserved key is in the group of that key: the
/// statement grouped the two together, since both are answered under one
/// member.
fn value_in_effect(text: Option<String>) -> GroupKeyValue {
    match text {
        Some(text) if text == NULL_URI.as_str() => GroupKeyValue::Null,
        Some(text) if text == keyword::NONE => GroupKeyValue::Absent,
        text => optional_value(text),
    }
}

/// What a value key of the form `code` is answered as.
///
/// # Errors
///
/// Returns [`StoredAggregationError::GroupKeyForm`] when `code` stands for no
/// form.
fn key_form(code: i32) -> Result<GroupKeyForm, StoredAggregationError> {
    GroupKeyForm::of_code(code).ok_or(StoredAggregationError::GroupKeyForm { code })
}

/// The key of the vocabulary term whose IRI a value-in-effect column holds.
///
/// # Errors
///
/// Returns [`StoredAggregationError::GroupKeyTerm`] when `text` is no name.
fn vocabulary_term(text: Option<String>) -> Result<GroupKeyValue, StoredAggregationError> {
    text.map_or(Ok(GroupKeyValue::Absent), |text| Ok(GroupKeyValue::Term(text.parse()?)))
}

/// Render a promoted `unitCode` group's uniform unit as its UN/CEFACT code.
///
/// The `GROUP BY` makes the unit uniform within each group, so the span is
/// `Uniform`: a present unit renders as its code, and an unannotated group is
/// the absent key.
fn unit_group_value(units: ObservedUnits) -> Result<GroupKeyValue, TemporalStoreError> {
    match units {
        ObservedUnits::Uniform(None) => Ok(GroupKeyValue::Absent),
        ObservedUnits::Uniform(Some(code)) => Ok(GroupKeyValue::Value(code.as_str().to_owned())),
        // A promoted unit facet is uniform per group by construction; a
        // non-uniform span here is a corrupt result rather than a value.
        ObservedUnits::Conflicting { .. } | ObservedUnits::UnitAndUnitless { .. } => Err(StoredAggregationError::NonUniformGroupUnit.into()),
    }
}

#[cfg(test)]
mod tests {
    use crate::aggregation_group_key_decode::{value_in_effect, vocabulary_term};
    use andromeda_ngsi_ld_model::temporal::aggregation_row::GroupKeyValue;
    use andromeda_ngsi_ld_vocabulary::{keyword, ngsi_ld_null::NULL_URI};
    use pretty_assertions::assert_eq;

    /// Clause 4.5.0 puts the NGSI-LD Null in the place of a null, and a null in
    /// effect is not the absence of a value.
    #[test]
    fn a_null_in_effect_is_keyed_apart_from_no_value_in_effect() {
        assert_eq!(value_in_effect(Some(keyword::NONE.to_owned())), GroupKeyValue::Absent);
        assert_eq!(value_in_effect(Some(NULL_URI.as_str().to_owned())), GroupKeyValue::Null);
        assert_eq!(value_in_effect(Some("north".to_owned())), GroupKeyValue::Value("north".to_owned()));
    }

    /// A term is read as its IRI even where that is a reserved text of a
    /// String, and as nothing but a name.
    #[test]
    fn a_vocabulary_term_is_keyed_by_its_name() {
        let iri = "https://example.com/vocab/north";
        assert_eq!(
            vocabulary_term(Some(iri.to_owned())).expect("a name"),
            GroupKeyValue::Term(iri.parse().expect("a name"))
        );
        assert!(vocabulary_term(Some("not a name".to_owned())).is_err());
    }
}
