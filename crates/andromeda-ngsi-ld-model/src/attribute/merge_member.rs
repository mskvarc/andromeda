//! One attribute member of a merge fragment (ETSI GS CIM 009 clause 5.5.12),
//! read from a compact node as clause 4.5.2.3 and its siblings read any
//! attribute member, with the instances a merge writes.
//!
//! Every level of nesting runs on sufficient stack, as the reading of an
//! entity's members does.

use crate::{
    attribute::{
        array_member::{ArrayMember, ElementShape, read_member_array},
        member_reading::MemberReading,
        merge_instance::MergeInstance,
        structure_budget::{self, Recorded},
    },
    node_refusal::{NodeReadError, NodeRefusal},
};
use andromeda_native_stack::on_sufficient_stack;
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_node::{CompactNode, NodeShape, null_spelling::is_member_ngsi_ld_null},
    concise_reading::{ObjectReading, ShapedMembers, read_object},
    reading_members::{ReadingMembers, reading_shape},
};
use andromeda_ngsi_ld_vocabulary::ngsi_ld_null::NULL_URI;
use serde::{Serialize, Serializer};
use std::slice::{from_mut, from_ref};

/// One attribute member of a merge fragment.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeMember {
    /// The NGSI-LD Null in place of the whole member: the attribute, or the
    /// sub-attribute, is removed (clause 5.5.12).
    NgsiLdNull,
    /// One instance.
    Single(Box<MergeInstance>),
    /// Several instances, each addressed by its `datasetId` (clause 4.5.5).
    Multiple(Vec<MergeInstance>),
}

impl MergeMember {
    /// The instances the member writes, each open to rewriting.
    pub fn instances_mut(&mut self) -> impl Iterator<Item = &mut MergeInstance> {
        let instances: &mut [MergeInstance] = match self {
            MergeMember::NgsiLdNull => &mut [],
            MergeMember::Single(instance) => from_mut(instance.as_mut()),
            MergeMember::Multiple(instances) => instances,
        };
        instances.iter_mut()
    }

    /// The instances the member writes; the NGSI-LD Null writes none.
    pub fn instances(&self) -> impl Iterator<Item = &MergeInstance> {
        let instances: &[MergeInstance] = match self {
            MergeMember::NgsiLdNull => &[],
            MergeMember::Single(instance) => from_ref(instance.as_ref()),
            MergeMember::Multiple(instances) => instances,
        };
        instances.iter()
    }
}

impl MemberReading for MergeMember {
    fn from_node<'n, N: CompactNode<'n>>(name: &str, member: N) -> Result<MergeMember, NodeReadError> {
        on_sufficient_stack(|| member_value(name, member))
    }

    fn from_fragment_node<'n, N: CompactNode<'n>>(name: &str, fragment: N) -> Result<MergeMember, NodeReadError> {
        on_sufficient_stack(|| {
            let members = match reading_shape(fragment) {
                NodeShape::Object(members) => members,
                shape @ (NodeShape::Null
                | NodeShape::Boolean(_)
                | NodeShape::Number(_)
                | NodeShape::String(_)
                | NodeShape::Array(_)
                | NodeShape::Geometry(_)) => {
                    return shaped_member_value(name, fragment, shape);
                }
            };
            match read_object(members.shaped()).map_err(|refusal| NodeReadError::from(NodeRefusal::Shape(AttributeNodeFault::of_object(refusal))))? {
                ObjectReading::Instance(family) => MergeInstance::from_members(name, Some(family), fragment, members).map(single),
                ObjectReading::GeoPropertyValue => MergeInstance::concise_geo_property(fragment).map(single),
                // The fragment is the instance it updates, whatever it names.
                ObjectReading::PropertyValue => MergeInstance::from_members(name, None, fragment, members).map(single),
            }
        })
    }
}

// Hand-written: the NGSI-LD Null is written as its string, beside the
// instances, which no derive of an untagged enum with a unit variant writes.
impl Serialize for MergeMember {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            MergeMember::NgsiLdNull => serializer.serialize_str(NULL_URI.as_str()),
            MergeMember::Single(instance) => instance.serialize(serializer),
            MergeMember::Multiple(instances) => instances.serialize(serializer),
        }
    }
}

/// Read one merge member on the stack the caller left.
fn member_value<'n, N: CompactNode<'n>>(name: &str, member: N) -> Result<MergeMember, NodeReadError> {
    shaped_member_value(name, member, reading_shape(member))
}

/// Read one merge member shaped as `shape` on the stack the caller left.
fn shaped_member_value<'n, N: CompactNode<'n>>(name: &str, member: N, shape: ElementShape<'n, N>) -> Result<MergeMember, NodeReadError> {
    if is_member_ngsi_ld_null(member, &shape, name) {
        return Ok(MergeMember::NgsiLdNull);
    }
    match shape {
        NodeShape::Array(items) => match read_member_array::<N, _>(items, Recorded::Instance, |item, shape| shaped_instance(name, item, shape))? {
            ArrayMember::Instances(instances) => Ok(MergeMember::Multiple(instances)),
            ArrayMember::PropertyValue => lone(member, || MergeInstance::concise_property(member)),
        },
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            lone(member, || shaped_instance(name, member, shape))
        }
    }
}

/// The member `read` reads as the one instance written in place of `member`,
/// recorded before it is read; the instances of an array are recorded as the
/// array is read. A merge instance may leave its family to the one held, so
/// it is counted for itself alone.
fn lone<'n, N: CompactNode<'n>>(member: N, read: impl FnOnce() -> Result<MergeInstance, NodeReadError>) -> Result<MergeMember, NodeReadError> {
    structure_budget::spend(member, Recorded::Instance);
    read().map(single)
}

/// Read one node written where one instance stands, shaped as `shape`.
fn shaped_instance<'n, N: CompactNode<'n>, E>(name: &str, node: N, shape: NodeShape<'n, E, ReadingMembers<'n, N>>) -> Result<MergeInstance, NodeReadError> {
    match shape {
        NodeShape::Null => Err(NodeRefusal::Null.into()),
        NodeShape::Geometry(_) => MergeInstance::concise_geo_property(node),
        NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) => MergeInstance::concise_property(node),
        NodeShape::Object(members) => {
            match read_object(members.shaped()).map_err(|refusal| NodeReadError::from(NodeRefusal::Shape(AttributeNodeFault::of_object(refusal))))? {
                ObjectReading::Instance(family) => MergeInstance::from_members(name, Some(family), node, members),
                ObjectReading::GeoPropertyValue => MergeInstance::concise_geo_property(node),
                ObjectReading::PropertyValue => MergeInstance::concise_property(node),
            }
        }
    }
}

/// One instance as the member it is alone.
fn single(instance: MergeInstance) -> MergeMember {
    MergeMember::Single(Box::new(instance))
}
