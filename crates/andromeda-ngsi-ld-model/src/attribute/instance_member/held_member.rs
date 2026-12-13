//! Holding a member of a compact instance written under a term that redefines
//! its core term: the JSON-LD processor reads it as written, so it is made
//! ready for the processor rather than judged as a member of the family.

use crate::{
    attribute::{
        held_attribute::hold_attribute_under,
        held_geometry::{GeoMember, HeldGeometry, hold_geometry_under},
        instance_member::{InstanceMembers, SortedValue, is_sub_attribute},
    },
    node_refusal::NodeReadError,
    redefined_reading::hold_under,
};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, compact_member_name::CompactMemberName},
    redefining_term::RedefiningTerm,
};

impl<'n, N: CompactNode<'n>> InstanceMembers<'n, N> {
    /// Hold `member`, written under `term` as the member `name` of an instance
    /// of `family` of the attribute named `attribute`, and mark the family's
    /// value member as held when it is the one so written. A `GeoProperty`
    /// `value` or `previousValue` is held as its held-geometry preparation
    /// takes it, and read as that member when the preparation leaves it
    /// unheld; a sub-attribute is held as its held-attribute preparation takes
    /// it.
    ///
    /// # Errors
    ///
    /// Returns the refusal of the held member.
    #[cold]
    pub(super) fn hold_redefined(
        &mut self,
        attribute: &str,
        family: AttributeType,
        name: &CompactMemberName<'n>,
        term: &RedefiningTerm,
        member: N,
    ) -> Result<(), NodeReadError> {
        let is_value = *name == family.compact_value_key();
        let geometry = if family != AttributeType::GeoProperty {
            None
        } else if is_value {
            Some(GeoMember::Value)
        } else if *name == family.previous_key() {
            Some(GeoMember::Previous)
        } else {
            None
        };
        if let Some(slot) = geometry {
            match hold_geometry_under(&mut self.redefined, term, member, slot)? {
                HeldGeometry::Held => {}
                HeldGeometry::Oversized(node) => {
                    match slot {
                        GeoMember::Value => self.value = Some(SortedValue::Node(node)),
                        GeoMember::Previous => self.previous = Some(node),
                    }
                    return Ok(());
                }
            }
        } else if is_sub_attribute(attribute, family, name) {
            hold_attribute_under(&mut self.redefined, term, member)?;
        } else {
            hold_under(&mut self.redefined, term, member)?;
        }
        if is_value && self.value.is_none() {
            self.value = Some(SortedValue::Redefined);
        }
        Ok(())
    }
}
