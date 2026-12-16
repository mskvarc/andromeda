//! Reading one attribute member of an entity from a compact node (ETSI GS CIM
//! 009 clauses 4.5.2.3, 4.5.5 and 5.2.4).
//!
//! A node written where an attribute stands is read as clause 4.5.2.3 and its
//! siblings read it ([`andromeda_ngsi_ld_representation::concise_reading`]):
//! an object is an instance of the family its `type` names or its value
//! member implies, a bare geometry a concise `GeoProperty`, anything else the
//! value of a concise Property; an array is the instances of a multi-attribute
//! or one value; the NGSI-LD Null in place of the whole member, in any spelling
//! that expands to it, is that Null. A node no clause admits is refused where
//! it stands. This is the reading every
//! compact document gets (a request, a peer's answer, a notification, a
//! compacted entity), so they cannot disagree on what a member is.
//!
//! An instance's sub-attributes are members too (clause 4.5.2), read by the
//! reading of the instance, so the reading recurses once per level of nesting,
//! about 40 KiB of stack per level in an unoptimized build. Every level runs on
//! sufficient stack.

use crate::{
    attribute::{
        array_member::{ArrayMember, ElementShape, read_member_array},
        instance::{Attribute, AttributeValue},
        member_reading::MemberReading,
        structure_budget::{self, Recorded},
    },
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
};
use andromeda_native_stack::on_sufficient_stack;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_node::{CompactNode, NodeShape, null_spelling::is_member_ngsi_ld_null},
    concise_reading::{ObjectReading, ShapedMembers, read_object},
    reading_members::{ReadingMembers, reading_shape},
};

impl MemberReading for AttributeValue {
    fn from_node<'n, N: CompactNode<'n>>(name: &str, member: N) -> Result<AttributeValue, NodeReadError> {
        on_sufficient_stack(|| member_value(name, member))
    }

    fn from_fragment_node<'n, N: CompactNode<'n>>(name: &str, fragment: N) -> Result<AttributeValue, NodeReadError> {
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
                ObjectReading::Instance(family) => Attribute::from_members(name, family, members.into_instance_members(fragment)).map(single),
                ObjectReading::GeoPropertyValue => Attribute::concise_geo_property(fragment).map(single),
                // The fragment is the instance itself, and a whole attribute
                // requires the value its family holds (clause 5.2.5).
                ObjectReading::PropertyValue => Err(NodeRefusal::Missing {
                    member: RefusedMember::Value(AttributeType::Property),
                }
                .into()),
            }
        })
    }
}

impl Attribute {
    /// The attribute instance a compact node written under the attribute
    /// name `name`, where one instance stands, is.
    ///
    /// # Errors
    ///
    /// As [`MemberReading::from_node`].
    pub fn from_node<'n, N: CompactNode<'n>>(name: &str, node: N) -> Result<Attribute, NodeReadError> {
        on_sufficient_stack(|| instance(name, node))
    }

    /// The attribute instance a compact node is, written where one instance
    /// stands under the attribute name `name` and shaped as `shape` already.
    ///
    /// # Errors
    ///
    /// As [`MemberReading::from_node`].
    pub(crate) fn from_shape<'n, N: CompactNode<'n>, E>(
        name: &str,
        node: N,
        shape: NodeShape<'n, E, ReadingMembers<'n, N>>,
    ) -> Result<Attribute, NodeReadError> {
        on_sufficient_stack(|| shaped_instance(name, node, shape))
    }
}

/// Read one attribute member on the stack the caller left.
fn member_value<'n, N: CompactNode<'n>>(name: &str, member: N) -> Result<AttributeValue, NodeReadError> {
    shaped_member_value(name, member, reading_shape(member))
}

/// Read one attribute member shaped as `shape` on the stack the caller left.
fn shaped_member_value<'n, N: CompactNode<'n>>(name: &str, member: N, shape: ElementShape<'n, N>) -> Result<AttributeValue, NodeReadError> {
    if is_member_ngsi_ld_null(member, &shape, name) {
        return Ok(AttributeValue::NgsiLdNull);
    }
    match shape {
        NodeShape::Array(items) => match read_member_array::<N, _>(items, Recorded::TypedInstance, |item, shape| {
            shaped_instance(name, item, shape).inspect(|instance| structure_budget::spend_contents(item, instance))
        })? {
            ArrayMember::Instances(instances) => Ok(AttributeValue::Multiple(instances)),
            ArrayMember::PropertyValue => lone(member, || Attribute::concise_property(member)),
        },
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            lone(member, || shaped_instance(name, member, shape))
        }
    }
}

/// The member `read` reads as the one instance written in place of `member`,
/// recorded as an instance of the entity model; the instances of an array are
/// recorded as the array is read.
fn lone<'n, N: CompactNode<'n>>(member: N, read: impl FnOnce() -> Result<Attribute, NodeReadError>) -> Result<AttributeValue, NodeReadError> {
    structure_budget::typed_instance(member, read).map(single)
}

/// Read one node written where one attribute instance stands.
fn instance<'n, N: CompactNode<'n>>(name: &str, node: N) -> Result<Attribute, NodeReadError> {
    shaped_instance(name, node, reading_shape(node))
}

/// Read one node written where one attribute instance stands, shaped as
/// `shape`: an object's members are read by [`read_object`] from the shape,
/// and the instance from the members held whole or walked again.
fn shaped_instance<'n, N: CompactNode<'n>, E>(name: &str, node: N, shape: NodeShape<'n, E, ReadingMembers<'n, N>>) -> Result<Attribute, NodeReadError> {
    match shape {
        NodeShape::Null => Err(NodeRefusal::Null.into()),
        NodeShape::Geometry(_) => Attribute::concise_geo_property(node),
        NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) => Attribute::concise_property(node),
        NodeShape::Object(members) => {
            match read_object(members.shaped()).map_err(|refusal| NodeReadError::from(NodeRefusal::Shape(AttributeNodeFault::of_object(refusal))))? {
                ObjectReading::Instance(family) => Attribute::from_members(name, family, members.into_instance_members(node)),
                ObjectReading::GeoPropertyValue => Attribute::concise_geo_property(node),
                ObjectReading::PropertyValue => Attribute::concise_property(node),
            }
        }
    }
}

/// One instance as the member it is alone.
fn single(instance: Attribute) -> AttributeValue {
    AttributeValue::Single(Box::new(instance))
}
