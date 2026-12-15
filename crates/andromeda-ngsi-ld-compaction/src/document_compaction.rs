//! Compacting a written document: the entity node and the instances of a
//! write, of a Temporal Evolution fragment (clause 4.5.7), or of an entity the
//! broker assembles for a response.
//!
//! A written instance carries what a stored one does, and also what only a
//! document can: an omitted family or value, several instances of one
//! `datasetId`, `instanceId` and `deletedAt`, and the NGSI-LD Null of a
//! deleted member, each in the expanded shape the canonical codec writes.

use crate::{
    carrier_items,
    compacted::{Compacted, CompactedObject},
    compacted_object_builder::CompactedObjectBuilder,
    compacted_type::CompactedType,
    expanded_item::ExpandedItem,
    reserved_terms::ReservedMember,
    selected_for::{Property, TypeName},
    term_context::TermContext,
    undecidable::Undecidable,
    walk::Walk,
};
use andromeda_ngsi_ld_entity::{
    document::{
        EntityDocument,
        attribute_member::AttributeMember,
        instance_document::InstanceDocument,
        slot::Slot,
        written_value::{ValueSlot, WrittenValue},
    },
    value_mode::Fragment,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, reference::NgsiLdReference, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use indexmap::IndexMap;

/// The items of one written member.
type WrittenItems<'a> = Vec<ExpandedItem<'a, Fragment>>;

impl Walk<'_> {
    /// Compact the entity node of a written document.
    pub(crate) fn compact_document<'a>(&mut self, document: &'a EntityDocument) -> Result<CompactedObject<'a>, Undecidable> {
        let mut result = CompactedObjectBuilder::new();
        let types = document
            .types()
            .iter()
            .map(|ty| self.terms.type_value(TypeName::Named(ty.as_str())))
            .collect::<Result<Vec<_>, _>>()?;
        match document.id() {
            Some(id) => self.write_stored_identity(&mut result, id.as_uri(), &types)?,
            None => self.write_identity(&mut result, None, &types)?,
        }
        let scope: Option<WrittenItems<'a>> = document.scope().map(|scope| match scope {
            Slot::Set(scope) => scope.as_slice().iter().map(|path| ExpandedItem::text(path.as_str())).collect(),
            Slot::Remove => vec![ExpandedItem::text(NULL_URI.as_str())],
        });
        if let Some(scope) = scope {
            self.compact_property(&mut result, Property::Reserved(ReservedMember::Scope), &scope)?;
        }
        self.compact_date_time_slot(&mut result, ReservedMember::ExpiresAt, document.expires_at())?;
        self.compact_members(&mut result, document.attributes())?;
        Ok(result.finish())
    }

    /// Compact one written instance node.
    pub(crate) fn compact_written_instance<'a>(&mut self, instance: &'a InstanceDocument) -> Result<Compacted<'a>, Undecidable> {
        let family = instance.family().map(|family| self.types.type_value(TypeName::Family(family))).transpose()?;
        self.members().compact_written_members(instance, family.as_slice())
    }

    /// Compact one written instance node of the types `family` compacted to,
    /// none when it names no family, in the active context.
    fn compact_written_members<'a>(&mut self, instance: &'a InstanceDocument, family: &[Option<CompactedType>]) -> Result<Compacted<'a>, Undecidable> {
        let mut result = CompactedObjectBuilder::new();
        self.write_identity(&mut result, None, family)?;
        match instance.value() {
            ValueSlot::Absent => {}
            ValueSlot::Set(value) => {
                let carrier = ReservedMember::carrier(value.carrier());
                self.compact_property(&mut result, Property::Reserved(carrier), &written_items(value, self.terms)?)?;
            }
            ValueSlot::Remove(carrier) => {
                let deletion: WrittenItems<'a> = carrier_items::deletion(*carrier, self.terms);
                self.compact_property(&mut result, Property::Reserved(ReservedMember::carrier(*carrier)), &deletion)?;
            }
        }
        self.compact_date_time_slot(&mut result, ReservedMember::ObservedAt, instance.observed_at())?;
        self.compact_date_time_slot(&mut result, ReservedMember::ExpiresAt, instance.expires_at())?;
        let created_at = instance.created_at().map(|instant| instant.to_string());
        let modified_at = instance.modified_at().map(|instant| instant.to_string());
        self.compact_date_time(&mut result, ReservedMember::CreatedAt, created_at.as_deref())?;
        self.compact_date_time(&mut result, ReservedMember::ModifiedAt, modified_at.as_deref())?;
        let deleted_at = instance.deleted_at().map(|instant| instant.to_string());
        self.compact_date_time(&mut result, ReservedMember::DeletedAt, deleted_at.as_deref())?;
        let dataset_id = instance.dataset_id().map(|dataset_id| ExpandedItem::stored_reference(dataset_id.as_uri()));
        self.compact_reference(&mut result, ReservedMember::DatasetId, dataset_id)?;
        let instance_id = instance.instance_id().map(|instance_id| ExpandedItem::stored_reference(instance_id.as_uri()));
        self.compact_reference(&mut result, ReservedMember::InstanceId, instance_id)?;
        if let Some(unit_code) = instance.unit_code() {
            let text = match unit_code {
                Slot::Set(unit_code) => unit_code.as_str(),
                Slot::Remove => NULL_URI.as_str(),
            };
            let item: [ExpandedItem<'a, Fragment>; 1] = [ExpandedItem::text(text)];
            self.compact_property(&mut result, Property::Reserved(ReservedMember::UnitCode), &item)?;
        }
        let value_type = instance.value_type().map(|value_type| {
            ExpandedItem::Reference(match value_type {
                Slot::Set(value_type) => self.terms.named_target(value_type.as_str()),
                Slot::Remove => self.terms.named_target(NULL_URI.as_str()),
            })
        });
        self.compact_reference(&mut result, ReservedMember::ValueType, value_type)?;
        if let Some(object_types) = instance.object_types() {
            let items: WrittenItems<'a> = match object_types {
                Slot::Set(object_types) => carrier_items::named_references(self.terms, object_types.iter().map(NgsiLdReference::as_str)),
                Slot::Remove => carrier_items::named_references(self.terms, [NULL_URI.as_str()]),
            };
            self.compact_property(&mut result, Property::Reserved(ReservedMember::ObjectType), &items)?;
        }
        self.compact_seals(&mut result, instance.proof_seals().entity_id(), instance.proof_seals().entity_types())?;
        self.compact_members(&mut result, instance.sub_attributes())?;
        Ok(Compacted::Object(result.finish()))
    }

    /// Compact every written attribute member into `result`: the instances of
    /// each, or the NGSI-LD Null standing for the whole attribute.
    fn compact_members<'a>(
        &mut self,
        result: &mut CompactedObjectBuilder<'a>,
        members: &'a IndexMap<AttributeName, AttributeMember>,
    ) -> Result<(), Undecidable> {
        for (name, member) in members {
            match member {
                AttributeMember::Remove => {
                    let null: [ExpandedItem<'a, Fragment>; 1] = [ExpandedItem::text(NULL_URI.as_str())];
                    self.compact_property(result, Property::Attribute(name.as_str()), &null)?;
                }
                AttributeMember::Instances(instances) => {
                    let Some(key) = self.terms.attribute_key(name.as_str())? else {
                        continue;
                    };
                    self.compact_attribute(result, &key, instances.iter().map(ExpandedItem::<Fragment>::WrittenInstance))?;
                }
            }
        }
        Ok(())
    }

    /// Compact a `DateTime` member a document sets or deletes.
    fn compact_date_time_slot(
        &mut self,
        result: &mut CompactedObjectBuilder<'_>,
        member: ReservedMember,
        slot: Option<&Slot<NgsiLdDateTime>>,
    ) -> Result<(), Undecidable> {
        let text = slot.map(|slot| match slot {
            Slot::Set(instant) => instant.to_string(),
            Slot::Remove => NULL_URI.as_str().to_owned(),
        });
        self.compact_date_time(result, member, text.as_deref())
    }
}

/// The items a written value holds under its carrier.
fn written_items<'a>(value: &'a WrittenValue, terms: &TermContext) -> Result<WrittenItems<'a>, Undecidable> {
    Ok(match value {
        WrittenValue::Value(values) => ExpandedItem::of_values(values.as_slice(), terms)?,
        WrittenValue::Geometry(geometry) => carrier_items::geometry(geometry),
        WrittenValue::Object(objects) => carrier_items::stored_references(objects.iter()),
        WrittenValue::LanguageMap(entries) => carrier_items::language_entries(entries),
        WrittenValue::Vocab(vocab) => carrier_items::named_references(terms, vocab.iter().map(NgsiLdReference::as_str)),
        WrittenValue::Json(json) => carrier_items::json_literals(json.as_slice()),
        WrittenValue::ValueList(items) => carrier_items::value_list(items, terms)?,
        WrittenValue::ObjectList(objects) => carrier_items::object_list(objects),
    })
}
