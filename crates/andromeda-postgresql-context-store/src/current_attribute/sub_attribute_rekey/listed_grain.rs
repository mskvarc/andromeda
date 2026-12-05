//! The grain of a row `sub_attribute_rekeys` lists: the Entity, attribute and
//! `datasetId` grain a `current_attributes` row is keyed by, read from the
//! columns a statement returns and matched against them.

use crate::current_attribute::sub_attribute_rekey::SubAttributeRekeyError;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, dataset_key::DatasetKey, entity_key::EntityKey};
use sea_query::ValueTuple;

/// The grain columns of one listed row as a statement reads them.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct GrainColumns {
    /// The row's Entity key.
    #[sqlx(rename = "entity_key")]
    pub(crate) entity: i64,
    /// The row's `attribute_names` key.
    #[sqlx(rename = "attribute_name_key")]
    pub(crate) attribute: i32,
    /// The row's `datasetId` grain key, the empty string for the default
    /// instance.
    #[sqlx(rename = "dataset_key")]
    pub(crate) dataset: String,
}

/// The grain of one listed row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedGrain {
    /// The row's Entity.
    pub(crate) entity: EntityKey,
    /// The row's attribute.
    pub(crate) attribute: AttributeNameKey,
    /// The `datasetId` of the row's instance, `None` for the default
    /// instance.
    pub(crate) dataset_id: Option<Identifier>,
}

impl ListedGrain {
    /// The grain key the row's `datasetId` is stored as.
    pub(crate) fn dataset_key(&self) -> DatasetKey<'_> {
        DatasetKey::of(self.dataset_id.as_ref())
    }
}

impl TryFrom<GrainColumns> for ListedGrain {
    type Error = SubAttributeRekeyError;

    fn try_from(columns: GrainColumns) -> Result<ListedGrain, SubAttributeRekeyError> {
        Ok(ListedGrain {
            entity: EntityKey::try_from(columns.entity)?,
            attribute: AttributeNameKey::from(columns.attribute),
            dataset_id: DatasetKey::stored(&columns.dataset).dataset_id()?,
        })
    }
}

/// The grain columns of a row, in key order.
pub(crate) const fn grain_columns() -> [CurrentAttributes; 3] {
    [CurrentAttributes::EntityKey, CurrentAttributes::AttributeNameKey, CurrentAttributes::DatasetKey]
}

/// The grains of `listed` as the tuples a grain is matched against.
pub(crate) fn grain_tuples(listed: &[ListedGrain]) -> Vec<ValueTuple> {
    listed
        .iter()
        .map(|grain| ValueTuple::Three(grain.entity.get().into(), grain.attribute.get().into(), grain.dataset_key().as_str().into()))
        .collect()
}
