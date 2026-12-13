//! The bind vectors the rows of many Entities travel in, one per staged column
//! of the `instances` staging
//! ([`instances_cte`](crate::current_attribute::staging::instances_cte)).
//!
//! Everything that turns a row into a column happens on the way in here: the
//! length split a String or a URI makes, the EWKB of a geometry in the column
//! its row holds it in, the array literal of the `objectType` keys, the
//! `sub_attribute_tree` each row's elements travel in beside the equality keys
//! its flattening derived, and the placement columns a row's placement sets.
//! The geometry a hoisted row keeps is not encoded at all.

use crate::{
    current_attribute::{
        hoisted_grain::{HeldGeometry, HoistedGeometry, HoistedGrain},
        placement::{KeyedGrain, Placement, StagedOrdinal},
        row::{CurrentAttributeRow, RowSystemTimes, WrittenTree},
        text_columns::TextColumns,
    },
    entity::staged_geometry::StagedGeometry,
};
use andromeda_ngsi_ld_geometry::form::GeometryForm;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_postgresql_attribute_instance::{
    name_keys::NameKeys,
    placed_value::{FieldValue, PlacedValue},
    stored_json::StoredJson,
    stored_members::InstanceMembers,
    stored_number::StoredNumber,
    stored_value::StoredValue,
    sub_attribute::{SubAttributeRecord, SubAttributeTree},
};
use andromeda_postgresql_encoding::{
    array_literal::IntegerArrayLiteral,
    ewkb::EwkbError,
    ewkb_binding::{geometry_bytes, reach_bytes},
};
use andromeda_postgresql_json::raw_json_column::RawJsonColumn;
use andromeda_postgresql_seaquery::{statement_arguments::StatementArguments, statement_slot::Slot};
use andromeda_postgresql_stored_values::{
    attribute_kind::AttributeKind,
    dataset_key::DatasetKey,
    entity_type_name_key::EntityTypeNameKey,
    stored_unit_code::stored_unit_code,
    value_kind::ValueKind,
};
use chrono::{DateTime, Utc};
use sea_query::SimpleExpr;
use thiserror::Error;

/// A row that cannot be staged.
#[derive(Debug, Error)]
pub enum StagedRowError {
    /// A geometry, of a row or of an element, has no EWKB encoding.
    #[error(transparent)]
    Geometry(#[from] EwkbError),
    /// A row would hold a data-integrity seal, which is stored only as a
    /// sub-attribute (clause 4.5.2.2).
    #[error("a data-integrity seal is stored only as a sub-attribute")]
    Seal,
}

/// The value columns one stored value occupies, exactly one of them set.
#[derive(Default)]
struct ValueColumns {
    /// `value_number`.
    number: Option<StoredNumber>,
    /// `value_string` and `value_long_text`.
    string: TextColumns,
    /// `value_boolean`.
    boolean: Option<bool>,
    /// `value_date_time`.
    date_time: Option<DateTime<Utc>>,
    /// The geometry as written, which the row holds in `value_geometry` or,
    /// hoisted, in `hoisted_geometry`.
    geometry: Option<GeometryForm>,
    /// `value_geometry_members`.
    geometry_members: Option<RawJsonColumn>,
    /// `value_object`.
    object: Option<RawJsonColumn>,
    /// `value_uri` and `value_long_uri`.
    uri: TextColumns,
}

impl ValueColumns {
    /// The columns `value` occupies, a String or a URI past its B-tree bound
    /// in its overflow column.
    fn of(value: StoredValue) -> Result<ValueColumns, StagedRowError> {
        let content = match PlacedValue::from(value) {
            PlacedValue::Field(content) => content,
            PlacedValue::Proof(_) => return Err(StagedRowError::Seal),
        };
        let mut columns = ValueColumns::default();
        match content {
            FieldValue::Number(number) => columns.number = Some(number),
            FieldValue::String(text) => columns.string = TextColumns::of_string(text),
            FieldValue::Boolean(flag) => columns.boolean = Some(flag),
            FieldValue::Geometry { form, members } => {
                columns.geometry = Some(form);
                columns.geometry_members = members.map(StoredJson::into_column);
            }
            FieldValue::Object(object) => columns.object = Some(object.into_column()),
            FieldValue::DateTime(instant) => columns.date_time = Some(instant),
            FieldValue::Uri(uri) => columns.uri = TextColumns::of_uri(String::from(uri)),
        }
        Ok(columns)
    }
}

/// The rows of many Entities, one vector per staged column, in bind order.
#[derive(Debug, Default)]
pub struct StagedRows<'a> {
    /// The identifier of the Entity each row belongs to.
    entity_ids: Vec<&'a str>,
    /// `attribute_name_key`.
    attribute_name_keys: Vec<i32>,
    /// `dataset_key`.
    dataset_keys: Vec<String>,
    /// `is_hoisted`.
    hoisted: Vec<bool>,
    /// `ordinal`, NULL on a row placed relative to the stored ordinals.
    ordinals: Vec<Option<i32>>,
    /// `attribute_kind`.
    attribute_kinds: Vec<i16>,
    /// `value_kind`.
    value_kinds: Vec<i16>,
    /// `value_number`.
    value_numbers: Vec<Option<StoredNumber>>,
    /// `value_string`.
    value_strings: Vec<Option<String>>,
    /// `value_long_text`.
    value_long_texts: Vec<Option<String>>,
    /// `value_boolean`.
    value_booleans: Vec<Option<bool>>,
    /// `value_date_time`.
    value_date_times: Vec<Option<DateTime<Utc>>>,
    /// `value_geometry`, as EWKB.
    value_geometries: Vec<Option<Vec<u8>>>,
    /// `value_geometry_reach`, as EWKB.
    value_geometry_reaches: Vec<Option<Vec<u8>>>,
    /// `value_geometry_members`.
    value_geometry_members: Vec<Option<RawJsonColumn>>,
    /// `value_object`.
    value_objects: Vec<Option<RawJsonColumn>>,
    /// `value_uri`.
    value_uris: Vec<Option<String>>,
    /// `value_long_uri`.
    value_long_uris: Vec<Option<String>>,
    /// `value_datatype_key`.
    value_datatype_keys: Vec<Option<i32>>,
    /// `value_language`.
    value_languages: Vec<Option<String>>,
    /// `value_type_key`.
    value_type_keys: Vec<Option<i32>>,
    /// `object_type_keys`, as array literals, NULL when the list is empty.
    object_type_keys: Vec<Option<IntegerArrayLiteral>>,
    /// `unit_code_id`.
    unit_code_ids: Vec<Option<i16>>,
    /// `observed_at`.
    observed_ats: Vec<Option<DateTime<Utc>>>,
    /// `created_at`.
    created_ats: Vec<DateTime<Utc>>,
    /// `modified_at`.
    modified_ats: Vec<DateTime<Utc>>,
    /// `expires_at`.
    expires_ats: Vec<Option<DateTime<Utc>>>,
    /// `sub_attributes`, NULL when the instance has none.
    sub_attributes: Vec<Option<SubAttributeTree>>,
    /// `sub_eq_keys`, as array literals, NULL when the tree holds no keyed
    /// value.
    sub_eq_keys: Vec<Option<IntegerArrayLiteral>>,
    /// `hoisted_geometry`, as EWKB, or kept as the stored hoisted row holds
    /// it, which `hoisted_kept` stages; none on a row holding no geometry
    /// there.
    hoisted_geometries: Vec<StagedGeometry<Vec<u8>>>,
    /// `shift`, set on a row placed at its stored ordinal shifted.
    shifts: Vec<Option<i32>>,
    /// `after_attribute_name_key`, set on a new instance a kept row precedes.
    after_attribute_name_keys: Vec<Option<i32>>,
    /// `after_dataset_key`, set with `after_attribute_name_key`.
    after_dataset_keys: Vec<Option<&'a str>>,
    /// `rank`, set on a new instance placed after the stored rows.
    ranks: Vec<Option<i32>>,
}

impl<'a> StagedRows<'a> {
    /// Stage the rows of the Entity `entity`, whose names the write resolved
    /// as `names`, each at its placement, the written geometry of its hoisted
    /// row kept or written as `hoisted` says.
    ///
    /// # Errors
    ///
    /// Returns [`StagedRowError`] when a geometry, of a row or of an element,
    /// cannot be encoded as EWKB, or a row holds a data-integrity seal.
    pub fn push(
        &mut self,
        entity: &'a Identifier,
        rows: Vec<CurrentAttributeRow<RowSystemTimes, Placement<KeyedGrain<'a>>, WrittenTree>>,
        names: &NameKeys,
        hoisted: HoistedGeometry,
    ) -> Result<(), StagedRowError> {
        let grain = HoistedGrain::of(names);
        for row in rows {
            let CurrentAttributeRow {
                ordinal: placement,
                members,
                system_times: RowSystemTimes { created_at, modified_at },
                sub_attributes: WrittenTree { elements, keys: sub_eq_keys },
            } = row;
            let InstanceMembers {
                attribute_name_key,
                dataset_id,
                attribute_kind,
                value,
                value_type_key,
                object_type_keys,
                unit_code,
                observed_at,
                expires_at,
            } = members;
            let datatype_key = value.datatype_key().map(EntityTypeNameKey::get);
            let language = value.language().map(|language| language.as_str().to_owned());
            let kind = ValueKind::code(value.kind());
            let values = ValueColumns::of(value)?;
            let elements = elements.into_iter().map(SubAttributeRecord::try_from).collect::<Result<Vec<_>, EwkbError>>()?;
            self.entity_ids.push(entity.as_str());
            self.attribute_name_keys.push(attribute_name_key.get());
            self.dataset_keys.push(DatasetKey::of(dataset_id.as_ref()).as_str().to_owned());
            let hoisting = grain.hoisting(attribute_name_key, dataset_id.as_ref());
            let HeldGeometry { indexed, hoisted: held } = hoisting.held(values.geometry.as_ref());
            self.hoisted.push(hoisting.stored());
            self.push_placement(placement);
            self.attribute_kinds.push(AttributeKind::code(attribute_kind));
            self.value_kinds.push(kind);
            self.value_numbers.push(values.number);
            self.value_strings.push(values.string.indexed);
            self.value_long_texts.push(values.string.overflow);
            self.value_booleans.push(values.boolean);
            self.value_date_times.push(values.date_time);
            self.value_geometries.push(geometry_bytes(indexed)?);
            self.value_geometry_reaches.push(reach_bytes(indexed));
            self.value_geometry_members.push(values.geometry_members);
            self.value_objects.push(values.object);
            self.value_uris.push(values.uri.indexed);
            self.value_long_uris.push(values.uri.overflow);
            self.value_datatype_keys.push(datatype_key);
            self.value_languages.push(language);
            self.value_type_keys.push(value_type_key.map(EntityTypeNameKey::get));
            self.object_type_keys
                .push((!object_type_keys.is_empty()).then(|| IntegerArrayLiteral::of(object_type_keys.iter().map(|key| i64::from(key.get())))));
            self.unit_code_ids.push(unit_code.map(stored_unit_code));
            self.observed_ats.push(observed_at);
            self.created_ats.push(created_at);
            self.modified_ats.push(modified_at);
            self.expires_ats.push(expires_at);
            self.sub_attributes.push((!elements.is_empty()).then_some(SubAttributeTree { elements }));
            self.sub_eq_keys.push(sub_eq_keys);
            self.hoisted_geometries.push(hoisted_column(held, hoisted)?);
        }
        Ok(())
    }

    /// Stage the columns of one row's `placement`: its ordinal, its shift, or
    /// the kept row it follows and its rank.
    fn push_placement(&mut self, placement: Placement<KeyedGrain<'a>>) {
        let (StagedOrdinal { ordinal, shift }, after, rank) = match placement {
            Placement::At(at) => (at.staged(), None, None),
            Placement::After { after, rank } => (StagedOrdinal { ordinal: None, shift: None }, after, Some(rank)),
        };
        self.ordinals.push(ordinal);
        self.shifts.push(shift);
        self.after_attribute_name_keys.push(after.map(|grain| grain.attribute_name_key.get()));
        self.after_dataset_keys.push(after.map(|grain| grain.dataset_key.as_str()));
        self.ranks.push(rank);
    }

    /// The number of rows staged.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entity_ids.len()
    }

    /// Whether no row is staged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entity_ids.is_empty()
    }

    /// What each staged row says of its `hoisted_geometry`, in staging order.
    #[must_use]
    pub fn hoisted_geometries(&self) -> &[StagedGeometry<Vec<u8>>] {
        &self.hoisted_geometries
    }

    /// Supply every staged column to a run, returning their slots in the
    /// order [`instances_cte`](crate::current_attribute::staging::instances_cte)
    /// reads them.
    ///
    /// Each column binds as the vector it was staged in, without a copy. The
    /// numbers, the JSON columns and the sub-attribute trees are external
    /// values: sea-query has no value for a non-finite `numeric` or for an
    /// array of `jsonb` or of a composite.
    pub(crate) fn into_slots(self, arguments: &mut StatementArguments<'a>) -> InstanceSlots {
        let hoisted_kept: Vec<bool> = self.hoisted_geometries.iter().map(StagedGeometry::is_kept).collect();
        InstanceSlots([
            arguments.value(self.entity_ids),
            arguments.value(self.attribute_name_keys),
            arguments.value(self.dataset_keys),
            arguments.value(self.hoisted),
            arguments.value(self.ordinals),
            arguments.value(self.attribute_kinds),
            arguments.value(self.value_kinds),
            arguments.external(self.value_numbers),
            arguments.value(self.value_strings),
            arguments.value(self.value_long_texts),
            arguments.value(self.value_booleans),
            arguments.value(self.value_date_times),
            arguments.value(self.value_geometries),
            arguments.value(self.value_geometry_reaches),
            arguments.external(self.value_geometry_members),
            arguments.external(self.value_objects),
            arguments.value(self.value_uris),
            arguments.value(self.value_long_uris),
            arguments.value(self.value_datatype_keys),
            arguments.value(self.value_languages),
            arguments.value(self.value_type_keys),
            arguments.value(literal_texts(self.object_type_keys)),
            arguments.value(self.unit_code_ids),
            arguments.value(self.observed_ats),
            arguments.value(self.created_ats),
            arguments.value(self.modified_ats),
            arguments.value(self.expires_ats),
            arguments.external(self.sub_attributes),
            arguments.value(literal_texts(self.sub_eq_keys)),
            arguments.value(self.hoisted_geometries.into_iter().map(StagedGeometry::into_ewkb).collect::<Vec<_>>()),
            arguments.value(hoisted_kept),
            arguments.value(self.shifts),
            arguments.value(self.after_attribute_name_keys),
            arguments.value(self.after_dataset_keys),
            arguments.value(self.ranks),
        ])
    }
}

/// The slots the staged columns of the attribute instances are supplied in,
/// in the order [`instances_cte`](crate::current_attribute::staging::instances_cte)
/// reads them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct InstanceSlots([Slot; 35]);

impl InstanceSlots {
    /// The arrays the slots stand for, as the expressions standing for them
    /// in the statement.
    pub(crate) fn arrays(&self) -> Vec<SimpleExpr> {
        self.0.iter().copied().map(Slot::expr).collect()
    }
}

/// The texts of a column of array literals, as the `text[]` value carries
/// them.
fn literal_texts(column: Vec<Option<IntegerArrayLiteral>>) -> Vec<Option<String>> {
    column.into_iter().map(|keys| keys.map(IntegerArrayLiteral::into_text)).collect()
}

/// The `hoisted_geometry` a row stages for the written geometry `held` it
/// holds there: none where it holds none, else kept unencoded or encoded as
/// `hoisted` says.
fn hoisted_column(held: Option<&GeometryForm>, hoisted: HoistedGeometry) -> Result<StagedGeometry<Vec<u8>>, EwkbError> {
    Ok(match (held, hoisted) {
        (None, HoistedGeometry::Kept | HoistedGeometry::Written) => StagedGeometry::Written(None),
        (Some(_), HoistedGeometry::Kept) => StagedGeometry::Kept,
        (Some(form), HoistedGeometry::Written) => StagedGeometry::Written(geometry_bytes(Some(form))?),
    })
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::{
            hoisted_grain::HoistedGeometry,
            round_trip_tests::{committed, dictionary, dictionary_of, document, ex, family, ngsi, property, with},
            row_edit::{Ordinals, RowEdit},
            staged_rows::StagedRows,
        },
        entity::staged_geometry::StagedGeometry,
    };
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier, time::system_instant::SystemInstant};
    use andromeda_ngsi_ld_number::JsonNumber;
    use andromeda_postgresql_encoding::{array_literal::IntegerArrayLiteral, ewkb_binding::geometry_bytes};
    use andromeda_postgresql_stored_values::sub_attribute_key::{
        key::{KeyedValue, SubAttributeKey, TextKind},
        path_hash::PathHash,
    };
    use chrono::{TimeZone, Utc};
    use sonic_rs::{Value, json};

    fn entity_id() -> Identifier {
        "urn:ngsi-ld:Building:1".parse().expect("a valid identifier")
    }

    /// The rows of `state` as a write that does `hoisted` to the hoisted
    /// row's geometry stages them, each at its written position.
    fn staged_as<'a>(id: &'a Identifier, state: &'a EntityState, hoisted: HoistedGeometry) -> StagedRows<'a> {
        let (keys, _) = dictionary(state);
        let edit = RowEdit::between(None, state, Ordinals::Relative).expect("an edit");
        let mut rows = StagedRows::default();
        rows.push(id, edit.rows(&keys).expect("a committed state flattens"), &keys, hoisted)
            .expect("every geometry encodes");
        rows
    }

    /// The rows of `state` as its create stages them, each at its written
    /// position.
    fn staged<'a>(id: &'a Identifier, state: &'a EntityState) -> StagedRows<'a> {
        staged_as(id, state, HoistedGeometry::Written)
    }

    /// A Property holding the number `value`.
    fn number(value: f64) -> Value {
        property(&json!([{"@value": value}]))
    }

    /// Each placement sets its own columns: a created row its ordinal, a
    /// rewritten kept row its shift, and a new instance the kept row it
    /// follows, if any, and its rank.
    #[test]
    fn each_placement_stages_its_own_columns() {
        let created = committed(&document(&json!({ex("a"): [number(1.0)]})));
        let previous = committed(&document(&json!({ex("b"): [number(2.0)], ex("c"): [number(3.0)]})));
        let dataset = with(number(4.0), &json!({ngsi("datasetId"): [{"@id": "urn:ds:1"}]}));
        let attributes = json!({ex("a"): [number(1.0)], ex("b"): [number(2.5)], ex("c"): [number(3.0), dataset]});
        let mut current = EntityState::from_slice(document(&attributes).to_string().as_bytes()).expect("a stored entity");
        let later = SystemInstant::new(Utc.with_ymd_and_hms(2026, 10, 9, 13, 0, 0).single().expect("a valid instant"));
        current.settle(Some(&previous), later);
        let (keys, _) = dictionary_of([&created, &current]);
        let (first, second) = (entity_id(), "urn:ngsi-ld:Building:2".parse::<Identifier>().expect("a valid identifier"));
        let creation = RowEdit::between(None, &created, Ordinals::Relative).expect("an edit");
        let update = RowEdit::between(Some(&previous), &current, Ordinals::Relative).expect("an edit");
        let mut rows = StagedRows::default();
        rows.push(&first, creation.rows(&keys).expect("the rows flatten"), &keys, HoistedGeometry::Written)
            .expect("every geometry encodes");
        rows.push(&second, update.rows(&keys).expect("the rows flatten"), &keys, HoistedGeometry::Written)
            .expect("every geometry encodes");
        let c = keys
            .attribute(&ex("c").parse().expect("a valid attribute name"))
            .expect("the dictionary records c")
            .get();
        pretty_assertions::assert_eq!(rows.ordinals, vec![Some(0), None, None, None]);
        pretty_assertions::assert_eq!(rows.shifts, vec![None, None, Some(1), None]);
        pretty_assertions::assert_eq!(rows.after_attribute_name_keys, vec![None, None, None, Some(c)]);
        pretty_assertions::assert_eq!(rows.after_dataset_keys, vec![None, None, None, Some("")]);
        pretty_assertions::assert_eq!(rows.ranks, vec![None, Some(1), None, Some(2)]);
    }

    /// A Property holding `sub_attributes`.
    fn holding(value: i64, sub_attributes: &Value) -> Value {
        with(property(&json!([{"@value": value}])), sub_attributes)
    }

    /// Every depth of an instance travels inside its own row, so an entity
    /// nested three levels deep beside a multi-object Relationship stages one
    /// row per top-level instance and no row for any sub-attribute.
    #[test]
    fn a_create_stages_every_depth_inside_its_rows() {
        let level3 = holding(3, &json!({}));
        let level2 = holding(2, &json!({ex("c"): [level3]}));
        let level1 = holding(1, &json!({ex("b"): [level2]}));
        let state = committed(&document(&json!({
            ex("a"): [level1],
            ex("rel"): [{"@type": family("Relationship"), ngsi("hasObject"): [{"@id": "urn:b"}, {"@id": "urn:a"}]}]
        })));
        let id = entity_id();
        let rows = staged(&id, &state);
        pretty_assertions::assert_eq!(rows.len(), 2);
        pretty_assertions::assert_eq!(rows.entity_ids, vec!["urn:ngsi-ld:Building:1"; 2]);
        let tree = rows.sub_attributes[0].as_ref().expect("the nested instance carries its tree");
        pretty_assertions::assert_eq!(tree.elements.iter().map(|element| element.parent).collect::<Vec<_>>(), vec![0, 1]);
        assert!(rows.sub_attributes[1].is_none(), "an instance without sub-attributes stages no tree");
        let keys = rows.sub_eq_keys[0].as_ref().map(|keys| keys.as_str().to_owned());
        assert!(
            keys.as_deref().is_some_and(|keys| keys.starts_with('{') && keys.matches(',').count() == 1),
            "one key per element value: {keys:?}"
        );
        assert!(rows.sub_eq_keys[1].is_none(), "an instance without sub-attributes stages no key");
        assert!(rows.value_uris[1].is_none());
        pretty_assertions::assert_eq!(
            rows.value_objects[1].as_ref().map(|object| object.0.text()),
            Some(r#"["urn:b","urn:a"]"#),
            "the objects of a multi-object Relationship stay in written order"
        );
    }

    /// The keys the flattening derives from a structured sub-attribute's
    /// values stage beside its row's tree, one per scalar member.
    #[test]
    fn the_keys_of_a_structured_sub_attribute_reach_the_staged_row() {
        let state = committed(&document(&json!({
            ex("a"): [holding(1, &json!({ex("reading"): [property(&json!([{"@value": 1}, {"@value": "x"}]))]}))]
        })));
        let (keys, _) = dictionary(&state);
        let id = entity_id();
        let rows = staged(&id, &state);
        let key = |name: &str| {
            keys.attribute(&name.parse::<AttributeName>().expect("an attribute name"))
                .expect("a dictionary key")
        };
        let path = PathHash::ROOT.child(key(ex("a"))).child(key(ex("reading")));
        let one = "1".parse::<JsonNumber>().expect("a number");
        let expected = format!(
            "{{{},{}}}",
            SubAttributeKey::of(path, KeyedValue::Number(one.decimal())).get(),
            SubAttributeKey::of(path, KeyedValue::Text("x", TextKind::String)).get()
        );
        pretty_assertions::assert_eq!(rows.sub_eq_keys[0].as_ref().map(IntegerArrayLiteral::as_str), Some(expected.as_str()));
    }

    /// A String or a URI past its B-tree bound stages in its overflow column,
    /// under the same value kind.
    #[test]
    fn long_strings_and_uris_stage_in_their_overflow_columns() {
        let long_text = "x".repeat(2049);
        let long_uri = format!("urn:ngsi-ld:{}", "y".repeat(1100));
        // `json!` orders the attributes by name: `far`, `note`, `short`.
        let state = committed(&document(&json!({
            ex("note"): [property(&json!([{"@value": long_text}]))],
            ex("short"): [property(&json!([{"@value": "short"}]))],
            ex("far"): [{"@type": family("Relationship"), ngsi("hasObject"): [{"@id": long_uri}]}]
        })));
        let id = entity_id();
        let rows = staged(&id, &state);
        pretty_assertions::assert_eq!(rows.value_long_uris[0].as_deref(), Some(long_uri.as_str()));
        assert!(rows.value_uris[0].is_none());
        pretty_assertions::assert_eq!(rows.value_long_texts[1].as_deref().map(str::len), Some(2049));
        assert!(rows.value_strings[1].is_none());
        pretty_assertions::assert_eq!(rows.value_strings[2].as_deref(), Some("short"));
        pretty_assertions::assert_eq!(rows.value_kinds, vec![7, 2, 2]);
    }

    /// The `objectType` keys travel as one array literal per row, NULL when the
    /// list is empty.
    #[test]
    fn object_type_keys_stage_as_an_array_literal() {
        let state = committed(&document(&json!({
            ex("owner"): [{
                "@type": family("Relationship"),
                ngsi("hasObject"): [{"@id": "urn:a"}],
                ngsi("hasObjectType"): [{"@id": ex("Person")}, {"@id": ex("Agent")}]
            }],
            ex("plain"): [{"@type": family("Relationship"), ngsi("hasObject"): [{"@id": "urn:b"}]}]
        })));
        let id = entity_id();
        let rows = staged(&id, &state);
        let literal = rows.object_type_keys[0].as_ref().map(|keys| keys.as_str().to_owned());
        assert!(
            literal.as_deref().is_some_and(|keys| keys.starts_with('{') && keys.matches(',').count() == 1),
            "{literal:?}"
        );
        assert!(rows.object_type_keys[1].is_none());
    }

    /// A `GeoProperty` instance at a Point, its `datasetId` `dataset` when
    /// given.
    fn located(dataset: Option<&str>) -> Value {
        let point = json!({
            "@type": ["https://purl.org/geojson/vocab#Point"],
            "https://purl.org/geojson/vocab#coordinates": [{"@list": [{"@value": 13.5}, {"@value": 52.25}]}]
        });
        let instance = json!({"@type": family("GeoProperty"), ngsi("hasValue"): [point]});
        match dataset {
            Some(dataset) => with(instance, &json!({ngsi("datasetId"): [{"@id": dataset}]})),
            None => instance,
        }
    }

    /// Clause 4.5.16.1 hoists the default `location` instance onto the
    /// location row, so its row alone is staged hoisted: not the `location`
    /// instance carrying a `datasetId`, nor the default instance of another
    /// `GeoProperty`.
    #[test]
    fn the_default_location_instance_is_staged_hoisted() {
        let state = committed(&document(&json!({
            ngsi("location"): [located(None), located(Some("urn:ds:1"))],
            ngsi("observationSpace"): [located(None)]
        })));
        let id = entity_id();
        let (keys, _) = dictionary(&state);
        let rows = staged(&id, &state);
        let key = |term: &str| {
            keys.attribute(&ngsi(term).parse().expect("a valid attribute name"))
                .expect("the dictionary records every attribute")
                .get()
        };
        let mut staged: Vec<_> = rows
            .attribute_name_keys
            .iter()
            .zip(&rows.dataset_keys)
            .zip(&rows.hoisted)
            .map(|((attribute, dataset), hoisted)| (*attribute, dataset.as_str(), *hoisted))
            .collect();
        staged.sort_unstable();
        let mut expected = vec![
            (key("location"), "", true),
            (key("location"), "urn:ds:1", false),
            (key("observationSpace"), "", false),
        ];
        expected.sort_unstable();
        pretty_assertions::assert_eq!(staged, expected);
    }

    /// Clause 4.7.2: a default `location` is held as its geometry whether it
    /// was written as an object or as a JSON string, so with a `bbox` and an
    /// `id` it is staged hoisted under the geometry kind (code 4), no text
    /// beside it, its written EWKB in `hoisted_geometry` and its `bbox` and
    /// `id` in its members.
    #[test]
    fn a_default_location_with_a_box_and_an_id_is_staged_hoisted_under_the_geometry_kind() {
        let mut point = located(None);
        point[ngsi("hasValue")][0]["@id"] = json!("urn:ngsi-ld:Geometry:1");
        point[ngsi("hasValue")][0]["https://purl.org/geojson/vocab#bbox"] =
            json!([{"@list": [{"@value": 13.5}, {"@value": 52.25}, {"@value": 13.5}, {"@value": 52.25}]}]);
        let state = committed(&document(&json!({ngsi("location"): [point]})));
        let id = entity_id();
        let rows = staged(&id, &state);
        let written = geometry_bytes(state.location_geometry()).expect("the point encodes");
        pretty_assertions::assert_eq!(rows.hoisted, vec![true]);
        pretty_assertions::assert_eq!(rows.value_kinds, vec![4]);
        pretty_assertions::assert_eq!(rows.value_strings, vec![None]);
        pretty_assertions::assert_eq!(rows.value_geometries, vec![None]);
        pretty_assertions::assert_eq!(rows.hoisted_geometries, vec![StagedGeometry::Written(written)]);
        assert!(rows.value_geometry_members[0].is_some(), "{:?}", rows.value_geometry_members);
    }

    /// The default `location` holding a `GeoJSON` object is staged hoisted
    /// with nothing in the columns the instance geometry indexes name (its
    /// repaired form derives from `value_geometry`, so it is NULL too) and
    /// its written EWKB in `hoisted_geometry`, not kept.
    #[test]
    fn a_default_location_is_staged_with_its_written_geometry_in_the_hoisted_column() {
        let state = committed(&document(&json!({ngsi("location"): [located(None)]})));
        let id = entity_id();
        let rows = staged(&id, &state);
        let written = geometry_bytes(state.location_geometry()).expect("the point encodes");
        assert!(written.is_some());
        pretty_assertions::assert_eq!(rows.hoisted, vec![true]);
        pretty_assertions::assert_eq!(rows.value_kinds, vec![4]);
        pretty_assertions::assert_eq!(rows.value_geometries, vec![None]);
        pretty_assertions::assert_eq!(rows.value_geometry_reaches, vec![None]);
        pretty_assertions::assert_eq!(rows.hoisted_geometries, vec![StagedGeometry::Written(written)]);
    }

    /// A kept geometry is neither encoded nor staged in any geometry column,
    /// only marked kept, so the update keeps what the stored row holds.
    #[test]
    fn a_kept_default_location_stages_no_geometry_and_marks_it_kept() {
        let state = committed(&document(&json!({ngsi("location"): [located(None)]})));
        let id = entity_id();
        let rows = staged_as(&id, &state, HoistedGeometry::Kept);
        pretty_assertions::assert_eq!(rows.hoisted, vec![true]);
        pretty_assertions::assert_eq!(rows.value_geometries, vec![None]);
        pretty_assertions::assert_eq!(rows.value_geometry_reaches, vec![None]);
        pretty_assertions::assert_eq!(rows.hoisted_geometries, vec![StagedGeometry::Kept]);
    }

    /// A `location` instance carrying a `datasetId` is not the hoisted one,
    /// so it keeps its geometry where the instance geometry indexes read it,
    /// whatever the write does to the hoisted row.
    #[test]
    fn a_location_instance_with_a_dataset_id_keeps_its_geometry_in_the_indexed_column() {
        let state = committed(&document(&json!({ngsi("location"): [located(Some("urn:ds:1"))]})));
        let id = entity_id();
        let rows = staged_as(&id, &state, HoistedGeometry::Kept);
        let written = geometry_bytes(state.location_geometry()).expect("the point encodes");
        assert!(written.is_some());
        pretty_assertions::assert_eq!(rows.hoisted, vec![false]);
        pretty_assertions::assert_eq!(rows.value_geometries, vec![written]);
        pretty_assertions::assert_eq!(rows.hoisted_geometries, vec![StagedGeometry::Written(None)]);
    }
}
