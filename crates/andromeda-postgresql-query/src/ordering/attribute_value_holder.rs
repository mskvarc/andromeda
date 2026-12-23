//! The typed value an ordering term reads off the one instance it orders by
//! (clause 4.23.1): the instance's own value, a member it carries, or a member
//! of its compound value, one typed column per kind beside the datatype the
//! value is declared as.

use crate::{
    declared_operand::{boolean_reading, number_order_reading, string_reading},
    ordering::{
        attribute_value_datatype::{NULL_TYPE, OrderedValue},
        attribute_value_order::ELEMENT_COLUMN,
    },
    q_predicate::{
        extended_filter_pattern::{CaseFolding, exact_tag_pattern, extended_filter_pattern},
        member_jsonpath::{expanded_jsonpath, literal_jsonpath},
        sub_attribute::{
            element_path::ElementPath,
            member_field::{single_type_name, type_name, unit_code_text},
        },
        value_object_member::is_json_property,
    },
};
use andromeda_ngsi_ld_query::{
    filter::{
        instance_metadata::InstanceMetadata,
        target_language::LanguageSelector,
        trailing_group::{MemberPath, TrailingGroup},
        value_path::ValuePath,
    },
    name_stage::Expanded,
};
use andromeda_ngsi_ld_vocabulary::{
    expanded::classes::{DATE, TIME},
    keyword,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, SubAttribute};
use andromeda_postgresql_seaquery::{
    cast::{cast, typed_null},
    json_type::{JsonType, jsonb_type_is, jsonb_typed_reading, jsonb_whole_text},
    jsonb::{jsonb_build_object, jsonb_path_query_first, jsonb_typeof},
    literal::{false_literal, int_literal, text_literal},
    operator::null_if,
    pg_operator::PgBinaryOperator,
    pg_type::PostgresType,
    structured_value::sub_attribute_value_object,
    unnest::composite_field,
};
use andromeda_postgresql_stored_values::{attribute_kind::AttributeKind, value_kind::ValueKind};
use sea_query::{Alias, CaseStatement, Expr as SeaExpr, ExprTrait, Func, SimpleExpr};

/// The typed value the read instance holds for the path, read off the
/// columns of `source`: `member` of the instance `element` locates when the
/// path ends on one.
pub(crate) fn ordered_value(path: &ValuePath<Expanded>, element: Option<&ElementPath>, member: Option<InstanceMetadata>, source: &Alias) -> OrderedValue {
    let holder = match element.map(|element| element.chain.is_empty()) {
        Some(false) => Holder::Element(SeaExpr::col((source.clone(), Alias::new(ELEMENT_COLUMN)))),
        Some(true) | None => Holder::Row(source.clone()),
    };
    match (element.and(member), &path.trailing) {
        (Some(field), None | Some(TrailingGroup::AllLanguages | TrailingGroup::Members(_) | TrailingGroup::Language(_))) => holder.member(field),
        (None, None | Some(TrailingGroup::AllLanguages)) => holder.own_value(),
        (None, Some(TrailingGroup::Members(members))) => holder.member_of_value(Some(members), path.target_language()),
        (None, Some(TrailingGroup::Language(language))) => holder.member_of_value(None, Some(language.selector())),
    }
}

/// The instance holding the ordered value: a row, or an element of a row.
enum Holder {
    /// A `current_attributes` row, read under this alias.
    Row(Alias),
    /// A `sub_attribute` element value.
    Element(SimpleExpr),
}

impl Holder {
    /// A field of a row and an element alike.
    fn field(&self, row: CurrentAttributes, element: SubAttribute) -> SimpleExpr {
        match self {
            Holder::Row(alias) => SeaExpr::col((alias.clone(), row)),
            Holder::Element(value) => composite_field(value.clone(), &element),
        }
    }

    /// Whether the holder holds a geometry: a row of the geometry kind, the
    /// hoisted row among them, whose geometry its location row holds, or an
    /// element holding one.
    fn holds_geometry(&self) -> SimpleExpr {
        match self {
            Holder::Row(alias) => SeaExpr::col((alias.clone(), CurrentAttributes::ValueKind)).eq(int_literal(i64::from(ValueKind::Geometry.code()))),
            Holder::Element(value) => composite_field(value.clone(), &SubAttribute::ValueGeometry).is_not_null(),
        }
    }

    /// The holder's `datasetId` (clause 4.5.5), NULL for the default
    /// instance, which a row keys by the empty string and an element records
    /// as NULL.
    fn dataset_id(&self) -> SimpleExpr {
        match self {
            Holder::Row(alias) => null_if(SeaExpr::col((alias.clone(), CurrentAttributes::DatasetKey)), text_literal("")),
            Holder::Element(value) => composite_field(value.clone(), &SubAttribute::DatasetId),
        }
    }

    /// The holder's structured value: a row's `value_object`, an element's
    /// read through `sub_attribute_value_object`, which reads the expanded
    /// proof of a data-integrity seal out of its own fields (clause 4.5.2.2).
    fn structured_value(&self) -> SimpleExpr {
        match self {
            Holder::Row(alias) => SeaExpr::col((alias.clone(), CurrentAttributes::ValueObject)),
            Holder::Element(value) => sub_attribute_value_object(SubAttribute::STRUCTURED_VALUE_FIELDS.map(|field| composite_field(value.clone(), &field))),
        }
    }

    /// The holder's own value: the typed field that is set, a scalar a JSON
    /// literal holds, the first string of a `languageMap`, a structured value,
    /// and a geometry as an Object.
    ///
    /// Clause 4.9 makes the target value of a `LanguageProperty` addressed
    /// with no language "a value from any of the key-value pairs held within
    /// the languageMap", a String, so a map ranks as a String and orders by the
    /// first string it holds as stored.
    fn own_value(&self) -> OrderedValue {
        let object = self.structured_value();
        let strings = match self {
            Holder::Row(_) => vec![
                self.field(CurrentAttributes::ValueString, SubAttribute::ValueString),
                self.field(CurrentAttributes::ValueLongText, SubAttribute::ValueString),
                self.field(CurrentAttributes::ValueUri, SubAttribute::ValueUri),
                self.field(CurrentAttributes::ValueLongUri, SubAttribute::ValueUri),
                self.first_language_string(object.clone()),
                json_text(object.clone()),
            ],
            Holder::Element(_) => vec![
                self.field(CurrentAttributes::ValueString, SubAttribute::ValueString),
                self.field(CurrentAttributes::ValueUri, SubAttribute::ValueUri),
                self.first_language_string(object.clone()),
                json_text(object.clone()),
            ],
        };
        let geometry = CaseStatement::new().case(self.holds_geometry(), jsonb_build_object([]));
        OrderedValue {
            number: Func::coalesce([
                self.field(CurrentAttributes::ValueNumber, SubAttribute::ValueNumber),
                json_number(object.clone()),
            ])
            .into(),
            boolean: Func::coalesce([
                self.field(CurrentAttributes::ValueBoolean, SubAttribute::ValueBoolean),
                json_boolean(object.clone()),
            ])
            .into(),
            date_time: self.field(CurrentAttributes::ValueDateTime, SubAttribute::ValueDateTime),
            kind: Some(self.field(CurrentAttributes::ValueKind, SubAttribute::ValueKind)),
            text: Func::coalesce(strings).into(),
            datatype: self.declared_datatype(),
            json_null: stored_json_null(object.clone()),
            object: Func::coalesce([json_compound(object), geometry.into()]).into(),
        }
    }

    /// The first string of the `languageMap` a `LanguageProperty` holder holds
    /// in `object`, as stored; `NULL` for every other family.
    fn first_language_string(&self, object: SimpleExpr) -> SimpleExpr {
        let family = self.field(CurrentAttributes::AttributeKind, SubAttribute::AttributeKind);
        CaseStatement::new()
            .case(
                SeaExpr::expr(family).eq(int_literal(i64::from(AttributeKind::LanguageProperty.code()))),
                object.json_get(int_literal(0)).json_get_text(text_literal(keyword::VALUE)),
            )
            .into()
    }

    /// The datatype IRI the value kind of the holder's own value declares: a
    /// `Date` or a `Time` held as text; `NULL` for every other kind.
    fn declared_datatype(&self) -> SimpleExpr {
        let kind = self.field(CurrentAttributes::ValueKind, SubAttribute::ValueKind);
        CaseStatement::new()
            .case(kind.clone().eq(int_literal(i64::from(ValueKind::Date.code()))), text_literal(DATE.as_str()))
            .case(kind.eq(int_literal(i64::from(ValueKind::Time.code()))), text_literal(TIME.as_str()))
            .into()
    }

    /// A member of the holder the path ends on, read as a `q` term reads it:
    /// an instant compares as one, and every other member as the String it
    /// is, a `unitCode` (clause 4.5.2) held as the `cefact-units` identity of
    /// the code as the code's text, a `valueType` and an `objectType` held as
    /// dictionary keys as the IRIs they name. An `objectType` listing several
    /// types is an array with no String to order by, and no stored instance
    /// holds an `instanceId`.
    fn member(&self, member: InstanceMetadata) -> OrderedValue {
        let no_instant = || typed_null(PostgresType::Timestamptz);
        let (date_time, text) = match member {
            InstanceMetadata::ObservedAt => (
                self.field(CurrentAttributes::ObservedAt, SubAttribute::ObservedAt),
                typed_null(PostgresType::Text),
            ),
            InstanceMetadata::CreatedAt => (
                self.field(CurrentAttributes::CreatedAt, SubAttribute::CreatedAt),
                typed_null(PostgresType::Text),
            ),
            InstanceMetadata::ModifiedAt => (
                self.field(CurrentAttributes::ModifiedAt, SubAttribute::ModifiedAt),
                typed_null(PostgresType::Text),
            ),
            InstanceMetadata::ExpiresAt => (
                self.field(CurrentAttributes::ExpiresAt, SubAttribute::ExpiresAt),
                typed_null(PostgresType::Text),
            ),
            InstanceMetadata::UnitCode => (
                no_instant(),
                unit_code_text(self.field(CurrentAttributes::UnitCodeId, SubAttribute::UnitCodeId)),
            ),
            InstanceMetadata::DatasetId => (no_instant(), self.dataset_id()),
            InstanceMetadata::ValueType => (no_instant(), type_name(self.field(CurrentAttributes::ValueTypeKey, SubAttribute::ValueTypeKey))),
            InstanceMetadata::ObjectType => (
                no_instant(),
                single_type_name(&self.field(CurrentAttributes::ObjectTypeKeys, SubAttribute::ObjectTypeKeys)),
            ),
            InstanceMetadata::InstanceId => (no_instant(), typed_null(PostgresType::Text)),
        };
        OrderedValue {
            number: typed_null(PostgresType::Numeric),
            boolean: typed_null(PostgresType::Boolean),
            date_time,
            text,
            datatype: typed_null(PostgresType::Text),
            object: typed_null(PostgresType::Jsonb),
            json_null: false_literal(),
            kind: None,
        }
    }

    /// The member of the holder's compound value a trailing path addresses
    /// (clause 4.23.3 EXAMPLE 4, `?orderBy=address[city]`), or the string of a
    /// target language.
    ///
    /// Clause 4.9 gives the spelling three readings and only the stored value
    /// says which applies, so each is looked up and the first that resolves is
    /// taken: a member of an expanded structured value, a member of a
    /// `JsonProperty`'s literal, and a target language of a `languageMap`. They
    /// cannot collide: a structured value has no `@language`, a `languageMap`
    /// no IRI-keyed members, and a literal is read only on a `JsonProperty`. A
    /// target language no member name spells (`name[en-GB]`) has the last
    /// reading alone. A member its `@type` declares an XSD number or
    /// `xsd:boolean` (annex C.6) is that number or Boolean, as a `q` term reads
    /// it.
    fn member_of_value(&self, members: Option<&MemberPath>, language: Option<LanguageSelector<'_>>) -> OrderedValue {
        let object = self.structured_value();
        let json_property = is_json_property(self.field(CurrentAttributes::AttributeKind, SubAttribute::AttributeKind));
        let mut readings = Vec::new();
        let declared = match members {
            Some(members) => {
                let node_path = expanded_jsonpath(&members.addressed);
                readings.push(jsonb_path_query_first(object.clone(), &format!("{node_path}.\"{}\"", keyword::VALUE)));
                readings.push(
                    CaseStatement::new()
                        .case(json_property, jsonb_path_query_first(object.clone(), &literal_jsonpath(&members.written)))
                        .into(),
                );
                jsonb_whole_text(jsonb_path_query_first(object.clone(), &format!("{node_path}.\"{}\"", keyword::TYPE)))
            }
            None => typed_null(PostgresType::Text),
        };
        if let Some(language) = language {
            readings.push(jsonb_path_query_first(object, &target_language_jsonpath(language)));
        }
        let member: SimpleExpr = Func::coalesce(readings).into();
        OrderedValue {
            // clone: each reading takes the member and its datatype afresh
            number: number_order_reading(member.clone(), declared.clone()),
            boolean: boolean_reading(member.clone(), declared.clone()),
            date_time: typed_null(PostgresType::Timestamptz),
            text: string_reading(member.clone(), declared.clone()),
            datatype: declared,
            json_null: jsonb_type_is(member.clone(), JsonType::Null),
            kind: None,
            object: json_compound(member),
        }
    }
}

/// The jsonpath selecting the value of the `languageMap` entries a target
/// language selects.
///
/// An ordering reads a tag by tag equality, compared case-insensitively as RFC
/// 5646 section 2.1.1 requires; an extended range has no equality reading and
/// filters (RFC 4647 section 3.3.2). The case fold is carried by the pattern
/// ([`CaseFolding::InThePattern`]) because jsonpath's `like_regex` takes no
/// collation: `flag "i"` would fold under the database's own locale, and a
/// database whose default folds case Turkish-style would turn `it-IT` into
/// `it-ıt` before the match.
fn target_language_jsonpath(language: LanguageSelector<'_>) -> String {
    let pattern = match language {
        LanguageSelector::Tag(tag) => exact_tag_pattern(tag.as_str(), CaseFolding::InThePattern),
        LanguageSelector::Range(_) => extended_filter_pattern(language, CaseFolding::InThePattern),
    };
    format!("$[*] ? (@.\"{}\" like_regex \"{pattern}\").\"{}\"", keyword::LANGUAGE, keyword::VALUE)
}

/// `json` read as a number when it is a JSON number.
fn json_number(json: SimpleExpr) -> SimpleExpr {
    jsonb_typed_reading(json, JsonType::Number, PostgresType::Numeric)
}

/// `json` read as a boolean when it is a JSON boolean.
fn json_boolean(json: SimpleExpr) -> SimpleExpr {
    jsonb_typed_reading(json, JsonType::Boolean, PostgresType::Boolean)
}

/// `json` read as text when it is a JSON string.
fn json_text(json: SimpleExpr) -> SimpleExpr {
    jsonb_typed_reading(json, JsonType::String, PostgresType::Text)
}

/// `json` when it is a structure: an object or an array.
fn json_compound(json: SimpleExpr) -> SimpleExpr {
    CaseStatement::new()
        .case(
            jsonb_typeof(json.clone()).is_in([JsonType::Object, JsonType::Array].map(|json_type| text_literal(json_type.into()))),
            json,
        )
        .into()
}

/// Whether the stored `value_object` is the JSON literal `null`: a Property
/// stores it expanded, `{"@value": null, "@type": "@json"}`, and a
/// `JsonProperty` stores the literal itself.
fn stored_json_null(object: SimpleExpr) -> SimpleExpr {
    let expanded = jsonb_build_object([
        text_literal(keyword::VALUE),
        typed_null(PostgresType::Jsonb),
        text_literal(keyword::TYPE),
        text_literal(keyword::JSON),
    ]);
    object.is_in([expanded, cast(text_literal(NULL_TYPE), PostgresType::Jsonb)])
}
