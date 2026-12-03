//! Compacting the nodes of a structured value (JSON-LD 1.1 API section 6.1,
//! the node-object case).
//!
//! What expansion makes of a JSON object inside a Property value is a node:
//! an optional `@id`, optional `@type` entries and members keyed by expanded
//! IRIs. Its compaction writes the `@id` and the types, then every member as an
//! expanded property, recursively. A `ListRelationship` item in its normalized
//! spelling (clause 4.5.22.2) is such a node too, holding one `hasObject`
//! reference.

use crate::{
    compacted::Compacted,
    compacted_mode::{CompactedMode, MemberValues},
    compacted_object_builder::CompactedObjectBuilder,
    expanded_item::ExpandedItem,
    node_target::NodeTarget,
    reserved_terms::ReservedMember,
    selected_for::{Property, TypeName},
    undecidable::Undecidable,
    walk::Walk,
};
use andromeda_ngsi_ld_entity::{expanded_value::ValueNode, value_mode::Stored};
use andromeda_ngsi_ld_lexicon::uri::Uri;
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;

impl Walk<'_> {
    /// Compact a node of a structured value.
    pub(crate) fn compact_value_node<'a, M: CompactedMode>(&mut self, node: &'a ValueNode<M>, id: Option<&NodeTarget>) -> Result<Compacted<'a>, Undecidable> {
        let mut result = CompactedObjectBuilder::with_capacity(usize::from(id.is_some()) + usize::from(!node.types().is_empty()) + node.members().len());
        let types = node
            .types()
            .iter()
            .map(|ty| self.terms.type_value(TypeName::Named(ty.as_str())))
            .collect::<Result<Vec<_>, _>>()?;
        self.write_identity(&mut result, id.map(NodeTarget::term), &types)?;
        for (name, member) in node.members() {
            let items = match M::member_values(member) {
                MemberValues::Values(values) => ExpandedItem::of_values(values, self.terms)?,
                MemberValues::Null => vec![ExpandedItem::text(NULL_URI.as_str())],
            };
            self.compact_property(&mut result, Property::Member(name.as_str()), &items)?;
        }
        Ok(Compacted::Object(result.finish()))
    }

    /// Compact a `ListRelationship` item written as a Relationship object,
    /// `{"hasObject": [{"@id": uri}]}`.
    pub(crate) fn compact_wrapped_object<'a>(&mut self, uri: &'a Uri) -> Result<Compacted<'a>, Undecidable> {
        let mut result = CompactedObjectBuilder::new();
        let target: [ExpandedItem<'a, Stored>; 1] = [ExpandedItem::stored_reference(uri)];
        self.compact_property(&mut result, Property::Reserved(ReservedMember::Object), &target)?;
        Ok(Compacted::Object(result.finish()))
    }
}
