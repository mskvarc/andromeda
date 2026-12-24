//! The index path of a Relationship naming an entity a context source holds, or
//! holds a part of (clause 4.5.23.1).
//!
//! The entities are named by their identifiers, so an index over the object
//! reaches the instances naming them, as it reaches those naming the entities a
//! hop read inward keeps: a single object through `idx_ca_value_uri`, several
//! through the containment `idx_ca_value_object` answers. Each candidate is a
//! match as it is read.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        instance_row::InstanceRow,
        keyed_branches::{branch, union_of},
        source_held_target::{reaching_relationship, several_objects_naming, single_object_among},
    },
};
use andromeda_ngsi_ld_query::filter::reading::source_held_targets::NamedTargets;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::SelectStatement;

/// `SELECT "entity_key"` over the Entities whose standing instance of
/// `relationship` reaches one of the entities `named` names, once for each such
/// instance.
pub(crate) fn target_candidates(relationship: AttributeNameKey, named: &NamedTargets, rows: &EntityRowRefs) -> Option<SelectStatement> {
    let row = InstanceRow::Current;
    union_of(
        [single_object_among(named.targets(), row), several_objects_naming(named.targets(), row)]
            .map(|naming| branch(rows, relationship, Some(naming), reaching_relationship(named.holders(), row))),
    )
}
