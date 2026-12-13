//! One attribute instance of a merge fragment (ETSI GS CIM 009 clause 5.5.12).
//!
//! A merge fragment writes only what it changes: clause 5.5.12 merges it into
//! the target "up to an arbitrary depth", so an instance may leave out the
//! value member its family otherwise requires, and it removes a member it
//! writes as the NGSI-LD Null (every member but `datasetId`, which "cannot be
//! deleted by setting it to the value urn:ngsi-ld:null"). The family is always
//! known: an instance names it in `type` or implies it by its value member,
//! and anything else written where an attribute stands is a concise Property
//! or `GeoProperty` value (clause 4.5.2.3).
//!
//! The output-only members a client cannot write (the `previous...` member,
//! the inline entities of a join, and the system timestamps of clause 4.8)
//! are not read. A member written under a term that redefines its core term,
//! and a typed value member holding one, are held as written for the JSON-LD
//! processor. A sub-attribute whose name the context maps to null is left
//! unread, as expansion drops it (clause 5.5.7), so the merge removes nothing
//! for it.

use crate::{
    attribute::{
        geo_property_value::GeoPropertyValue,
        instance_member::{InstanceMembers, SortedValue},
        instance_node::{geo_refusal, json, required, typed_value_member, value_refusal},
        member_reading::MemberReading,
        member_value_reading::{optional_dataset_member, optional_instance_id_member},
        merge_member::MergeMember,
        merge_value::MergeValue,
        nested_null::NestedMergeMember,
        one_or_many::OneOrMany,
        patched::{Patched, patched_instant_member, patched_member},
        structure_budget::{self, Recorded},
        unit_code_member::patched_unit_code_member,
        value::NgsiLdValue,
        value_member::ValueMember,
    },
    formed_string::FormedString,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember, RefusedNode},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    coerced_term::CoercedTerm,
    identifier::Identifier,
    time::rendering::instant_text,
};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::member_name::{NameStanding, member_name_reading},
    compact_node::{CompactNode, compact_member_name::CompactMemberName},
    concise_reading::ShapedMembers,
    reading_members::ReadingMembers,
    redefined_members::RedefinedMembers,
    string_literal::{is_null_string, string_literal},
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use cefact_units::UnitCode;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::{borrow::Cow, mem};

/// How a merge fragment wrote an instance.
///
/// Table 6.5.3.4-1's `format=simplified` reads every member that names no
/// family as the bare value of the attribute the target holds, so an instance
/// naming none keeps the JSON it was written as for that reading.
#[derive(Debug, Clone, PartialEq)]
pub enum Declaration {
    /// As an object naming its family in `type`.
    Typed,
    /// As an object naming no `type`, as written: its value member implies
    /// its family (clause 4.5.2.3 and its siblings), and clauses 5.5.8 and
    /// 5.5.12 keep the type of the attribute it updates.
    Untyped(JsonLiteral),
    /// As the bare value of a concise Property or `GeoProperty`, as written
    /// (clauses 4.5.2.3 and 4.7.3).
    Concise(JsonLiteral),
}

/// One attribute instance of a merge fragment.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeInstance {
    /// The family the instance names or implies; none for a bare Attribute
    /// Fragment that writes neither a `type` nor a value member (clauses
    /// 5.6.4 and 5.6.17 give it the family of the attribute it updates).
    pub family: Option<AttributeType>,
    /// How the fragment wrote the instance.
    pub declaration: Declaration,
    /// The family's value member, when written.
    pub value: Option<Patched<MergeValue>>,
    /// `unitCode`, a Property's own, in the form it is written in.
    pub unit_code: Option<Patched<FormedString<UnitCode>>>,
    /// `valueType`, the property families' own.
    pub value_type: Option<Patched<CoercedTerm>>,
    /// `objectType`, the relationship families' own.
    pub object_type: Option<Patched<OneOrMany<CoercedTerm>>>,
    /// The `entityIdSealed` of an `ngsildproof` Property (clause 4.5.2.2).
    pub entity_id_sealed: Option<JsonLiteral>,
    /// The `entityTypeSealed` of an `ngsildproof` Property (clause 4.5.2.2).
    pub entity_type_sealed: Option<JsonLiteral>,
    /// `datasetId`, which addresses the instance and is never removed.
    pub dataset_id: Option<Identifier>,
    /// `expiresAt` (clause 4.22).
    pub expires_at: Option<Patched<DateTime<Utc>>>,
    /// `instanceId`.
    pub instance_id: Option<Identifier>,
    /// `observedAt`.
    pub observed_at: Option<Patched<DateTime<Utc>>>,
    /// The sub-attributes, by name, in written order.
    pub sub_attributes: IndexMap<AttributeName, MergeMember>,
    /// The members written under a term that redefines their core term, or
    /// holding a member written under one, held as written for the JSON-LD
    /// processor; empty for an instance written with no such term.
    pub redefined: RedefinedMembers,
}

impl MergeInstance {
    /// The instance of `family` the compact object `node`, written under the
    /// attribute name `name`, is; `members` are its members as its reading
    /// holds them, and the instance is read from them whole or from the
    /// object's members walked again.
    ///
    /// # Errors
    ///
    /// Returns [`NodeReadError::Refused`] when the members are no instance of
    /// `family`, located at the member at fault.
    pub(crate) fn from_members<'n, N: CompactNode<'n>>(
        name: &str,
        family: Option<AttributeType>,
        node: N,
        members: ReadingMembers<'n, N>,
    ) -> Result<MergeInstance, NodeReadError> {
        let declaration = if members.shaped().contains(keyword::TYPE_ALIAS) {
            Declaration::Typed
        } else {
            written(node, Declaration::Untyped)?
        };
        // An instance that names no family is read as the Property clause
        // 4.5.2.3 infers for it; it carries no value member to read as one.
        let reading = family.unwrap_or(AttributeType::Property);
        let mut members = InstanceMembers::sorted(name, reading, members.into_instance_members(node))?;
        let mut redefined = mem::take(&mut members.redefined);
        let value = match members.value {
            None | Some(SortedValue::Redefined) => None,
            Some(SortedValue::Node(node)) if is_null_value(reading, node) => Some(Patched::Null),
            Some(SortedValue::Node(node)) => {
                let node = required(node, RefusedMember::Value(reading))?;
                match typed_value_member(SortedValue::Node(node), &mut redefined, reading.compact_value_key(), |node| {
                    MergeValue::from_node(reading, node)
                })? {
                    ValueMember::Read(value) => Some(Patched::Set(value)),
                    ValueMember::Redefined => None,
                }
            }
        };
        let system = &members.system;
        let mut sub_attributes = IndexMap::with_capacity(members.sub_attributes.len());
        for (member, (checked, node)) in &members.sub_attributes {
            if structure_budget::is_spent(*node) {
                break;
            }
            let attribute_name = CompactMemberName::of_parts(Cow::Borrowed(&**member), *checked)
                .attribute_name()
                .map_err(|source| NodeReadError::from(NodeRefusal::AttributeName(source)).within_member(member))?;
            if member_name_reading(member, NameStanding::Attribute, node.key_terms()).is_dropped() {
                continue;
            }
            structure_budget::spend(*node, Recorded::Member);
            let value = MergeMember::from_node(member, *node).map_err(|error| error.within_member(member))?;
            sub_attributes.insert(attribute_name, value);
        }
        Ok(MergeInstance {
            family,
            declaration,
            value,
            unit_code: patched_unit_code_member(name, members.unit_code)?,
            value_type: patched_member(members.value_type, RefusedMember::ValueType)?,
            object_type: patched_member(members.object_type, RefusedMember::ObjectType)?,
            entity_id_sealed: members.entity_id_sealed.map(|seal| json(seal, RefusedMember::EntityIdSealed)).transpose()?,
            entity_type_sealed: members.entity_type_sealed.map(|seal| json(seal, RefusedMember::EntityTypeSealed)).transpose()?,
            dataset_id: optional_dataset_member(system.dataset_id)?,
            expires_at: patched_instant_member(system.expires_at, RefusedMember::ExpiresAt)?,
            instance_id: optional_instance_id_member(system.instance_id)?,
            observed_at: patched_instant_member(system.observed_at, RefusedMember::ObservedAt)?,
            sub_attributes,
            redefined,
        })
    }

    /// The concise Property a bare value written where an attribute stands
    /// abbreviates (clause 4.5.2.3).
    ///
    /// # Errors
    ///
    /// Returns the refusal of the value.
    pub(crate) fn concise_property<'n, N: CompactNode<'n>>(node: N) -> Result<MergeInstance, NodeReadError> {
        let member = RefusedMember::Value(AttributeType::Property);
        let value = NgsiLdValue::from_node(node).map_err(|refusal| NodeReadError::from(value_refusal(member, refusal)))?;
        Ok(MergeInstance::of_value(written(node, Declaration::Concise)?, MergeValue::Property(value)))
    }

    /// The concise `GeoProperty` a bare geometry written where an attribute
    /// stands abbreviates (clause 4.7.3).
    ///
    /// # Errors
    ///
    /// Returns the refusal of the geometry.
    pub(crate) fn concise_geo_property<'n, N: CompactNode<'n>>(node: N) -> Result<MergeInstance, NodeReadError> {
        let family = AttributeType::GeoProperty;
        let member = RefusedMember::Value(family);
        let mut redefined = RedefinedMembers::default();
        let value = match typed_value_member(SortedValue::Node(node), &mut redefined, family.compact_value_key(), |node| {
            GeoPropertyValue::from_node(node).map_err(|refusal| NodeReadError::from(geo_refusal(member, refusal)))
        })? {
            ValueMember::Read(value) => Some(Patched::Set(MergeValue::GeoProperty(value))),
            ValueMember::Redefined => None,
        };
        Ok(MergeInstance {
            value,
            redefined,
            ..MergeInstance::of_family(written(node, Declaration::Concise)?, family)
        })
    }

    /// The instance of `family` whose value is `written`: how Table
    /// 6.5.3.4-1's `format=simplified` reads a member that names no family,
    /// for an attribute the target holds as a `family`.
    ///
    /// # Errors
    ///
    /// Returns the [`RefusedNode`] of a value `family` does not hold, located
    /// from the value.
    pub fn of_family_value(family: AttributeType, written: &JsonLiteral) -> Result<MergeInstance, RefusedNode> {
        match MergeValue::from_node(family, written.piece()) {
            // clone: the instance keeps the JSON it was written as beside the value read from it.
            Ok(value) => Ok(MergeInstance::of_value(Declaration::Concise(written.clone()), value)),
            Err(NodeReadError::Refused(refused)) => Err(refused),
        }
    }

    /// The `value` the instance writes as a String, when it is an object naming
    /// no `type` (clause 4.5.2.3 infers the Property it then is), as the JSON
    /// it is written as: bare or as a value object.
    #[must_use]
    pub fn untyped_text(&self) -> Option<&JsonLiteral> {
        if let Declaration::Untyped(_) = self.declaration
            && self.family == Some(AttributeType::Property)
            && let Some(Patched::Set(MergeValue::Property(value))) = &self.value
            && matches!(string_literal(value.literal().piece()), Ok(Some(_)))
        {
            Some(value.literal())
        } else {
            None
        }
    }

    /// Read the [`MergeInstance::untyped_text`] of the instance as the value
    /// of a `GeoProperty`: written onto an attribute the target holds as one,
    /// a fragment naming no `type` keeps it a `GeoProperty` (clauses 5.5.8 and
    /// 5.5.12), and its string is the geometry it encodes (clause 4.7.2). An
    /// instance writing no such text is left as it is.
    ///
    /// # Errors
    ///
    /// Returns the [`RefusedNode`] of a string that encodes no geometry clause
    /// 4.7.1 admits, located at the `value`.
    pub fn read_text_as_geometry(&mut self) -> Result<(), RefusedNode> {
        let Some(text) = self.untyped_text() else {
            return Ok(());
        };
        let family = AttributeType::GeoProperty;
        let value = match MergeValue::from_node(family, text.piece()) {
            Ok(value) => value,
            Err(NodeReadError::Refused(refused)) => return Err(refused),
        };
        self.family = Some(family);
        self.value = Some(Patched::Set(value));
        Ok(())
    }

    /// The instance writing `value` alone, of the family the value is one of.
    #[must_use]
    pub fn of_value(declaration: Declaration, value: MergeValue) -> MergeInstance {
        let mut instance = MergeInstance::of_family(declaration, value.family());
        instance.value = Some(Patched::Set(value));
        instance
    }

    /// The instance of `family` writing no member yet.
    fn of_family(declaration: Declaration, family: AttributeType) -> MergeInstance {
        MergeInstance {
            family: Some(family),
            declaration,
            value: None,
            unit_code: None,
            value_type: None,
            object_type: None,
            entity_id_sealed: None,
            entity_type_sealed: None,
            dataset_id: None,
            expires_at: None,
            instance_id: None,
            observed_at: None,
            sub_attributes: IndexMap::new(),
            redefined: RedefinedMembers::default(),
        }
    }
}

// Hand-written: the instance is written as its family's normalized object,
// whose members depend on the family and on which of them the fragment wrote.
impl Serialize for MergeInstance {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        if let Some(family) = self.family {
            map.serialize_entry(keyword::TYPE_ALIAS, family.short_name())?;
            if let Some(value) = &self.value {
                map.serialize_entry(family.compact_value_key(), value)?;
            }
        }
        optional_entry(&mut map, compact_properties::UNIT_CODE, self.unit_code.as_ref())?;
        optional_entry(&mut map, compact_properties::VALUE_TYPE, self.value_type.as_ref())?;
        optional_entry(&mut map, compact_properties::OBJECT_TYPE, self.object_type.as_ref())?;
        optional_entry(&mut map, compact_properties::ENTITY_ID_SEALED, self.entity_id_sealed.as_ref())?;
        optional_entry(&mut map, compact_properties::ENTITY_TYPE_SEALED, self.entity_type_sealed.as_ref())?;
        optional_entry(&mut map, compact_properties::DATASET_ID, self.dataset_id.as_ref())?;
        optional_entry(
            &mut map,
            compact_properties::EXPIRES_AT,
            self.expires_at.as_ref().map(|patched| patched.map(|at| instant_text(*at))).as_ref(),
        )?;
        optional_entry(&mut map, compact_properties::INSTANCE_ID, self.instance_id.as_ref())?;
        optional_entry(
            &mut map,
            compact_properties::OBSERVED_AT,
            self.observed_at.as_ref().map(|patched| patched.map(|at| instant_text(*at))).as_ref(),
        )?;
        for (name, member) in &self.sub_attributes {
            map.serialize_entry(name.as_str(), &NestedMergeMember(member))?;
        }
        self.redefined.write_into(&mut map)?;
        map.end()
    }
}

/// Whether the value member `node` of an instance of `family` is the NGSI-LD
/// Null: the string, bare or as the value object compaction writes it in
/// under a default language (JSON-LD 1.1 API section 6.3.2). The string alone
/// is the Null under the `@json` term `json`, where a value object is JSON
/// data, and under the `@language` map `languageMap`, where every key of an
/// object is a language tag (Expansion Algorithm step 13.7), `@value` too.
fn is_null_value<'n, N: CompactNode<'n>>(family: AttributeType, node: N) -> bool {
    match family {
        AttributeType::JsonProperty | AttributeType::LanguageProperty => node.is_ngsi_ld_null(),
        AttributeType::Property
        | AttributeType::Relationship
        | AttributeType::VocabProperty
        | AttributeType::GeoProperty
        | AttributeType::ListProperty
        | AttributeType::ListRelationship => is_null_string(node),
    }
}

/// The declaration `declaration` makes of the JSON an instance naming no
/// `type` was written as.
fn written<'n, N: CompactNode<'n>>(node: N, declaration: fn(JsonLiteral) -> Declaration) -> Result<Declaration, NodeReadError> {
    node.literal().map(declaration).map_err(|source| {
        NodeRefusal::Literal {
            member: RefusedMember::Value(AttributeType::Property),
            source,
        }
        .into()
    })
}

/// Write `value` under `key` when present.
fn optional_entry<M: SerializeMap, T: Serialize>(map: &mut M, key: &str, value: Option<&T>) -> Result<(), M::Error> {
    value.map_or(Ok(()), |value| map.serialize_entry(key, value))
}

#[cfg(test)]
mod tests {
    use crate::attribute::{
        member_reading::MemberReading,
        merge_instance::{Declaration, MergeInstance},
        merge_member::MergeMember,
        merge_value::MergeValue,
        patched::Patched,
    };
    use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
    use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
    use andromeda_ngsi_ld_representation::{
        container_terms::ContainerTerms,
        context_terms::ContextTerms,
        core_term_aliases::CoreTermAliases,
        expansion_key_terms::ExpansionKeyTerms,
    };
    use sonic_rs::{Value, json};

    /// The one instance `written` is as a merge fragment's member, read under
    /// a context redefining `value` under `v` and `coordinates` under `c`.
    fn instance(written: &Value) -> MergeInstance {
        let mut aliases = CoreTermAliases::keyword_spellings().clone();
        aliases.redefine("v", "value");
        aliases.redefine("c", "coordinates");
        let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
        let text = RawJson::validated(written.to_string()).expect("the member is JSON");
        let member = <MergeMember as MemberReading>::from_node("member", terms.reading().read(text.piece())).expect("the member reads");
        let mut instances = member.instances();
        match (instances.next(), instances.next()) {
            (Some(instance), None) => instance.clone(),
            other => panic!("one instance: {other:?}"),
        }
    }

    /// The members `instance` holds as written, each as its core member, its
    /// key and its JSON.
    fn held(instance: &MergeInstance) -> Vec<(&'static str, String, Value)> {
        instance
            .redefined
            .iter()
            .map(|member| {
                (
                    member.core(),
                    member.key().as_str().to_owned(),
                    sonic_rs::from_str(member.value().piece().text()).expect("JSON"),
                )
            })
            .collect()
    }

    /// Clause 5.5.12 lets a merge leave its value out, so a value written under
    /// a term that redefines `value`, and a concise geometry holding a member
    /// written under one, are held as written and leave the value unset; the
    /// instance is written with them for the JSON-LD processor.
    #[test]
    fn a_merge_value_held_as_written_leaves_the_value_unset() {
        let typed = instance(&json!({"type": "Property", "v": [1]}));
        assert!(typed.value.is_none(), "{typed:?}");
        pretty_assertions::assert_eq!(typed.family, Some(AttributeType::Property));
        pretty_assertions::assert_eq!(held(&typed), vec![("value", "v".to_owned(), json!([1]))]);
        pretty_assertions::assert_eq!(
            sonic_rs::to_string(&typed)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the instance writes"),
            json!({"type": "Property", "v": [1]})
        );
        let geometry = json!({"type": "Point", "c": [1, 2]});
        let concise = instance(&geometry);
        assert!(concise.value.is_none(), "{concise:?}");
        pretty_assertions::assert_eq!(concise.family, Some(AttributeType::GeoProperty));
        pretty_assertions::assert_eq!(
            concise.declaration,
            Declaration::Concise(JsonLiteral::admit(&geometry.to_string()).expect("JSON"))
        );
        pretty_assertions::assert_eq!(held(&concise), vec![("value", "value".to_owned(), geometry)]);
    }

    #[test]
    fn a_merge_value_under_the_core_term_is_read() {
        let read = instance(&json!({"type": "Property", "value": 1}));
        assert!(read.redefined.is_empty(), "{read:?}");
        assert!(matches!(read.value, Some(Patched::Set(MergeValue::Property(_)))), "{read:?}");
    }
}
