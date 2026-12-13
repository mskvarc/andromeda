//! What the upgrade stored for a string, read back through the broker's own
//! decoders: the positions and the members of a current row, an element or a
//! queued instance, and the columns beside them.

use crate::{
    encoded_geometry::written::FOOTPRINT,
    fixtures::{statements::name, test_error::UpgradeTestError},
};
use andromeda_ngsi_ld_entity::{geometry_value::ExpandedGeoJsonMembers, node_id::NodeId};
use andromeda_ngsi_ld_geometry::{bounding_box::BoundingBox, form::GeometryForm, written_geometry::WrittenGeometry};
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_postgresql_attribute_instance::{
    stored_value::StoredValue,
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
};
use andromeda_postgresql_context_store::{
    current_attribute::row::{CurrentAttributeRow, RowSystemTimes},
    entity_state_record::instance_record::AttributeInstanceRecord,
};
use andromeda_postgresql_encoding::ewkb_binding::reach_bytes;
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, postgis::st_as_ewkb, statement::Statement};
use sea_query::{Expr, ExprTrait, Func, Query, SimpleExpr};
use sqlx::PgPool;

/// The fields of `attribute_instance_record`, in declaration order, each the
/// `current_attributes` column of its name.
const RECORD_FIELDS: [&str; 25] = [
    "created_at",
    "modified_at",
    "attribute_name_key",
    "ordinal",
    "attribute_kind",
    "value_kind",
    "value_date_time",
    "observed_at",
    "expires_at",
    "value_datatype_key",
    "value_type_key",
    "unit_code_id",
    "value_boolean",
    "dataset_key",
    "value_number",
    "value_string",
    "value_language",
    "value_geometry",
    "value_geometry_members",
    "value_object",
    "value_uri",
    "value_long_text",
    "value_long_uri",
    "object_type_keys",
    "sub_attributes",
];

/// A geometry as the broker reads it from what the upgrade stored.
#[derive(Debug)]
pub(crate) struct ReadGeometry {
    /// The positions.
    pub(crate) form: GeometryForm,
    /// The members stored beside them, `None` when none is.
    pub(crate) members: Option<ExpandedGeoJsonMembers>,
}

impl ReadGeometry {
    /// The geometry `value` holds, read as the broker reads a stored
    /// `GeoProperty` value.
    pub(crate) fn of(value: StoredValue) -> Result<ReadGeometry, UpgradeTestError> {
        match value {
            StoredValue::Geometry { form, members } => {
                let attribute: AttributeName = FOOTPRINT.parse().expect("the footprint is an attribute name");
                let members = members
                    .map(|members| ExpandedGeoJsonMembers::from_stored(&attribute, members.get()))
                    .transpose()?
                    .flatten();
                Ok(ReadGeometry { form, members })
            }
            other @ (StoredValue::Number { .. }
            | StoredValue::String { .. }
            | StoredValue::Boolean { .. }
            | StoredValue::DeclaredNumber { .. }
            | StoredValue::DeclaredBoolean { .. }
            | StoredValue::DateTime { .. }
            | StoredValue::Date { .. }
            | StoredValue::Time { .. }
            | StoredValue::Object(_)
            | StoredValue::Uri(_)
            | StoredValue::Proof(_)) => Err(UpgradeTestError::NotAGeometry { kind: other.kind() }),
        }
    }

    /// The geometry the element `record` holds.
    pub(crate) fn of_element(record: SubAttributeRecord) -> Result<ReadGeometry, UpgradeTestError> {
        ReadGeometry::of(SubAttributeElement::try_from(record)?.members.value)
    }

    /// The `id` kept beside the positions.
    pub(crate) fn id(&self) -> Option<&str> {
        self.members.as_ref().and_then(ExpandedGeoJsonMembers::id).map(NodeId::as_str)
    }

    /// The `bbox` kept beside the positions.
    pub(crate) fn bbox(&self) -> Option<&BoundingBox> {
        self.members.as_ref().and_then(ExpandedGeoJsonMembers::bbox)
    }

    /// How many foreign members are kept beside the positions.
    pub(crate) fn foreign_members(&self) -> usize {
        self.members.as_ref().map_or(0, |members| members.foreign().len())
    }
}

/// The top-level instance the queued `record` holds, read as the broker reads
/// a queued instance: its geometry, and its sub-attributes.
pub(crate) fn queued_instance(record: AttributeInstanceRecord) -> Result<(ReadGeometry, Vec<SubAttributeElement>), UpgradeTestError> {
    let row = CurrentAttributeRow::<Option<RowSystemTimes>>::try_from(record)?;
    Ok((ReadGeometry::of(row.members.value)?, row.sub_attributes))
}

/// The geometry and the sub-attributes of the default instance of
/// `attribute_key` of the Entity `entity_key`, read as the broker reads a
/// current row.
pub(crate) async fn current_instance(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<(ReadGeometry, Vec<SubAttributeElement>), UpgradeTestError> {
    let row = current_row(pool, entity_key, attribute_key).await?;
    Ok((ReadGeometry::of(row.members.value)?, row.sub_attributes))
}

/// The default instance of `attribute_key` of the Entity `entity_key`, read
/// as the broker reads a current row, its written geometry from
/// `value_geometry` or `hoisted_geometry`, whichever holds it.
pub(crate) async fn current_row(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<CurrentAttributeRow<Option<RowSystemTimes>>, UpgradeTestError> {
    let fields: Vec<SimpleExpr> = RECORD_FIELDS
        .iter()
        .map(|field| match *field {
            "value_geometry" => Func::coalesce([Expr::col(name("value_geometry")), Expr::col(name("hoisted_geometry"))]).into(),
            column => Expr::col(name(column)),
        })
        .collect();
    let record = Query::select()
        .expr(cast(Expr::tuple(fields), PostgresType::AttributeInstanceRecord))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .and_where(Expr::col(name("attribute_name_key")).eq(attribute_key))
        .and_where(Expr::col(name("dataset_key")).eq(""))
        .to_owned()
        .to_query_scalar::<AttributeInstanceRecord>()
        .fetch_one(pool)
        .await?;
    Ok(CurrentAttributeRow::try_from(record)?)
}

/// Which of `value_geometry` and `hoisted_geometry` a row holds a geometry
/// in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeometryColumns {
    /// Neither.
    Neither,
    /// `value_geometry`, as every row but the hoisted one.
    ValueGeometry,
    /// `hoisted_geometry`, as the hoisted row.
    HoistedGeometry,
    /// Both.
    Both,
}

impl GeometryColumns {
    /// The columns of the two whose presence is `value` and `hoisted`.
    const fn of(value: bool, hoisted: bool) -> GeometryColumns {
        match (value, hoisted) {
            (false, false) => GeometryColumns::Neither,
            (true, false) => GeometryColumns::ValueGeometry,
            (false, true) => GeometryColumns::HoistedGeometry,
            (true, true) => GeometryColumns::Both,
        }
    }
}

/// The columns beside the value of one converted current row.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ConvertedColumns {
    /// `value_kind`.
    pub(crate) value_kind: i16,
    /// Whether the row still holds a text or an annotation of one.
    pub(crate) holds_text: bool,
    /// The columns of the two that hold a geometry.
    pub(crate) geometry_columns: GeometryColumns,
    /// `value_geometry_valid` as EWKB.
    pub(crate) valid: Option<Vec<u8>>,
    /// Whether `value_geometry_reach` holds a reach.
    pub(crate) stores_reach: bool,
}

/// The columns beside the value of the default instance of `attribute_key`
/// of the Entity `entity_key`.
pub(crate) async fn converted_columns(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<ConvertedColumns, UpgradeTestError> {
    let present = |column: &str| Expr::col(name(column)).is_not_null();
    let holds_text = present("value_string")
        .or(present("value_long_text"))
        .or(present("value_language"))
        .or(present("value_datatype_key"));
    let select = Query::select()
        .column(name("value_kind"))
        .expr(holds_text)
        .expr(present("value_geometry"))
        .expr(present("hoisted_geometry"))
        .expr(st_as_ewkb(Expr::col(name("value_geometry_valid"))))
        .expr(present("value_geometry_reach"))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .and_where(Expr::col(name("attribute_name_key")).eq(attribute_key))
        .and_where(Expr::col(name("dataset_key")).eq(""))
        .to_owned();
    let (value_kind, holds_text, in_value_geometry, in_hoisted_geometry, valid, stores_reach) =
        select.to_query_as::<(i16, bool, bool, bool, Option<Vec<u8>>, bool)>().fetch_one(pool).await?;
    Ok(ConvertedColumns {
        value_kind,
        holds_text,
        geometry_columns: GeometryColumns::of(in_value_geometry, in_hoisted_geometry),
        valid,
        stores_reach,
    })
}

/// The great-circle reach the default instance of `attribute_key` of the
/// Entity `entity_key` stores, as EWKB, `None` where it stores none.
pub(crate) async fn stored_reach(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<Option<Vec<u8>>, UpgradeTestError> {
    let select = Query::select()
        .expr(st_as_ewkb(Expr::col(name("value_geometry_reach"))))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .and_where(Expr::col(name("attribute_name_key")).eq(attribute_key))
        .and_where(Expr::col(name("dataset_key")).eq(""))
        .to_owned();
    Ok(select.to_query_scalar::<Option<Vec<u8>>>().fetch_one(pool).await?)
}

/// The positions the JSON text `text` encodes, read by the broker's own
/// geometry reader.
pub(crate) fn written_form(text: &str) -> Result<GeometryForm, UpgradeTestError> {
    Ok(WrittenGeometry::from_encoded(text, None)?.into_geometry()?.form().clone())
}

/// The great-circle reach the broker's own write stores beside the geometry
/// the JSON text `text` encodes, as EWKB, `None` where the write stores none.
pub(crate) fn written_reach(text: &str) -> Result<Option<Vec<u8>>, UpgradeTestError> {
    Ok(reach_bytes(Some(&written_form(text)?)))
}
