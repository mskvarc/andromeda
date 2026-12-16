//! The Scope a written Temporal Evolution carries, read from its `scope`
//! member: the paths of clause 4.18, or a reified Scope, "a temporal
//! representation of a Property" (clause 4.5.6) whose instances date the
//! paths. A reified Scope is recorded as a document of its own beside the
//! evolution's, so it is read against a budget of its own.

use crate::{
    attribute::{
        instance::Attribute,
        member_value_reading::present_member_by,
        structure_budget::{self, Recorded},
    },
    node_refusal::{NodeReadError, RefusedMember},
    scope_member::ScopeMember,
    temporal::{
        simplified_unfold::{instances_of_shape, listed_items},
        written_temporal_entity::WrittenScope,
    },
};
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeKind, NodeMembers, NodeShape},
    value_budget::BudgetStanding,
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};

/// The Scope a node writes, and the standing of the document a reified Scope
/// is counted in: a history of instances when it is one instance object or a
/// non-empty array of them (clause 4.5.6), the paths of clause 4.18
/// otherwise.
///
/// An array of instances opens with an object, so its elements are shaped
/// once, to tell instances from paths and to read the instances; an array
/// opening with anything else is read as paths without being shaped.
///
/// # Errors
///
/// Returns the refusal of an instance of a reified Scope, or of paths no
/// clause 4.18 Scope is.
pub(crate) fn written_scope<'n, N: CompactNode<'n>>(node: N) -> Result<(Option<WrittenScope>, BudgetStanding), NodeReadError> {
    match node.shape() {
        NodeShape::Object(members) if holds_no_value(&members) => reified(node, || {
            instances_of_shape(compact_properties::SCOPE, node, NodeShape::Object(members)).map(|(instances, _)| instances)
        }),
        NodeShape::Array(items) if items.first().is_some_and(|item| item.node_kind() == NodeKind::Object) => {
            let shaped: Vec<_> = items.into_iter().map(|item| (item, item.shape())).collect();
            if shaped.iter().all(|(_, shape)| is_instance_object(shape)) {
                return reified(node, || listed_items(compact_properties::SCOPE, shaped));
            }
            scope_paths(node)
        }
        NodeShape::Null
        | NodeShape::Boolean(_)
        | NodeShape::Number(_)
        | NodeShape::String(_)
        | NodeShape::Array(_)
        | NodeShape::Object(_)
        | NodeShape::Geometry(_) => scope_paths(node),
    }
}

/// The reified Scope whose instances `read` reads from `node`. The write
/// records them as a document of their own beside the evolution's, which the
/// count holds to the entity value limit apart (clause 6.3.2), so they are
/// recorded against a budget of their own: the document, its one member and
/// the instances.
fn reified<'n, N: CompactNode<'n>>(
    node: N,
    read: impl FnOnce() -> Result<Vec<Attribute>, NodeReadError>,
) -> Result<(Option<WrittenScope>, BudgetStanding), NodeReadError> {
    let (instances, standing) = structure_budget::apart(node, || {
        structure_budget::spend(node, Recorded::Document);
        structure_budget::spend(node, Recorded::Member);
        read()
    });
    Ok((Some(WrittenScope::Reified(instances?)), standing))
}

/// The Scope paths of clause 4.18 a node writes, recorded with the
/// evolution that carries them.
fn scope_paths<'n, N: CompactNode<'n>>(node: N) -> Result<(Option<WrittenScope>, BudgetStanding), NodeReadError> {
    let paths = present_member_by(node, RefusedMember::Scope, ScopeMember::from_node)?;
    Ok((Some(WrittenScope::Paths(paths)), BudgetStanding::Within))
}

/// Whether a node shaped as `shape` is an object standing for a Scope
/// instance.
fn is_instance_object<'n, N: CompactNode<'n>>(shape: &NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> bool {
    match shape {
        NodeShape::Object(members) => holds_no_value(members),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => false,
    }
}

/// Whether the members of an object hold no `@value`. One that does is a
/// value object (JSON-LD 1.1 section 9.5), the form compaction writes a Scope
/// string in under a default language (JSON-LD 1.1 API section 6.3.2), so it
/// is one Scope item, whatever it holds beside, and never an instance.
fn holds_no_value<N: Copy>(members: &NodeMembers<'_, N>) -> bool {
    !members.contains(keyword::VALUE)
}
