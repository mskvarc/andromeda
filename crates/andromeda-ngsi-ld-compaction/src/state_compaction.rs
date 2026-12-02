//! Compacting the entity node of entity state (clause 5.2.4).
//!
//! The stored document's one node carries the entity's `@id` and `@type`, its
//! `scope` (clause 4.18) as plain string value objects, its `expiresAt`
//! (clause 4.22) as a `DateTime`, and its attributes.

use crate::{
    compacted::CompactedObject,
    expanded_item::ExpandedItem,
    node_target::NodeTarget,
    reserved_terms::ReservedMember,
    selected_for::{Property, TypeName},
    undecidable::Undecidable,
    walk::Walk,
};
use andromeda_ngsi_ld_entity::{entity_state::EntityState, value_mode::Stored};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;

impl Walk<'_> {
    /// Compact the entity node of `state`, writing the clause 4.8 times of its
    /// top-level instances as `system_times` says.
    pub(crate) fn compact_state<'a>(&mut self, state: &'a EntityState, system_times: SysAttrsInclusion) -> Result<CompactedObject<'a>, Undecidable> {
        let mut result = CompactedObject::new();
        let types = state
            .types()
            .as_slice()
            .iter()
            .map(|ty| self.terms.type_value(TypeName::Named(ty.as_str())))
            .collect::<Result<Vec<_>, _>>()?;
        let id = NodeTarget::stored(state.id().as_uri());
        self.write_identity(&mut result, Some(id.term()), &types)?;
        if let Some(scope) = state.scope() {
            let paths: Vec<ExpandedItem<'a, Stored>> = scope.as_slice().iter().map(|path| ExpandedItem::text(path.as_str())).collect();
            self.compact_property(&mut result, Property::Reserved(ReservedMember::Scope), &paths)?;
        }
        let expires_at = state.expires_at().map(|instant| instant.to_string());
        self.compact_date_time(&mut result, ReservedMember::ExpiresAt, expires_at.as_deref())?;
        self.compact_stored_attributes(&mut result, state.attributes(), system_times)?;
        Ok(result)
    }
}
