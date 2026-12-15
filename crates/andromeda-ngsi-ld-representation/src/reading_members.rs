//! The members of an object written where an attribute stands, as the reading
//! of the attribute holds them between telling what the object is and reading
//! its instance.
//!
//! An object of a few members is walked once and all of its members held, so
//! the check for the NGSI-LD Null, the reading of its shape and the reading of
//! its instance share one walk. An object of more members holds only those
//! the reading of its shape looks at, and its instance is read from a second
//! walk, so the reading never holds every member of an object of as many
//! members as a request body can carry.

use crate::{
    compact_node::{CompactNode, NodeMembers, NodeShape, compact_member_name::CompactMemberName},
    concise_reading::ShapedMembers,
};
use andromeda_ngsi_ld_geometry::geometry_member::GeometryMember;
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_vocabulary::keyword;
use std::vec::IntoIter;

/// The most members an object may have for the reading to hold them all.
/// An attribute object carries a handful of members beside its
/// sub-attributes, and the Null is spelled with at most a few.
const WHOLE_MEMBERS: usize = 32;

/// The members the reading makes room for at once: an instance's `type`,
/// value, `observedAt`, `unitCode` and `datasetId` and a few more, so the
/// common attribute object is held in one allocation.
const FIRST_ROOM: usize = 8;

/// The members of an object written where an attribute stands, as the
/// reading holds them.
#[derive(Debug)]
pub enum ReadingMembers<'n, N> {
    /// Every member, in written order: the object has at most
    /// [`WHOLE_MEMBERS`].
    Whole(NodeMembers<'n, N>),
    /// The members `read_object` reads, in written order: the object has
    /// more, and is walked again for the rest.
    Narrowed(NodeMembers<'n, N>),
}

impl<'n, N: CompactNode<'n>> ReadingMembers<'n, N> {
    /// The members `members` hands over, held whole when there are few of
    /// them and narrowed otherwise.
    fn held(mut members: impl Iterator<Item = (CompactMemberName<'n>, N)>) -> ReadingMembers<'n, N> {
        let mut whole = Vec::with_capacity(FIRST_ROOM);
        for member in members.by_ref() {
            whole.push(member);
            if whole.len() > WHOLE_MEMBERS {
                return ReadingMembers::Narrowed(NodeMembers::new(
                    whole.into_iter().chain(members).filter(|(name, _)| is_read_member(name)).collect(),
                ));
            }
        }
        ReadingMembers::Whole(NodeMembers::new(whole))
    }

    /// Every member of the object `node` is, in written order, for the
    /// reading of its instance: the held members of a whole object, a second
    /// walk of a larger one.
    #[must_use]
    pub fn into_instance_members(self, node: N) -> InstanceMembersWalk<'n, N> {
        match self {
            ReadingMembers::Whole(members) => InstanceMembersWalk::Held(members.into_iter()),
            ReadingMembers::Narrowed(_) => InstanceMembersWalk::Walked(match node.walk() {
                NodeShape::Object(members) => Some(members),
                NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_) => None,
            }),
        }
    }
}

/// The members the shape of the object is read from: every member of a
/// whole object, those `read_object` reads of a larger one.
impl<'n, N> ShapedMembers<'n, N> for ReadingMembers<'n, N> {
    fn shaped(&self) -> &NodeMembers<'n, N> {
        match self {
            ReadingMembers::Whole(members) | ReadingMembers::Narrowed(members) => members,
        }
    }
}

/// Every member of an object, for the reading of its instance, in written
/// order.
#[derive(Debug)]
pub enum InstanceMembersWalk<'n, N: CompactNode<'n>> {
    /// The members held whole.
    Held(IntoIter<(CompactMemberName<'n>, N)>),
    /// The members walked again, or none when the node is no object.
    Walked(Option<N::Members>),
}

impl<'n, N: CompactNode<'n>> Iterator for InstanceMembersWalk<'n, N> {
    type Item = (CompactMemberName<'n>, N);

    fn next(&mut self) -> Option<(CompactMemberName<'n>, N)> {
        match self {
            InstanceMembersWalk::Held(members) => members.next(),
            InstanceMembersWalk::Walked(members) => members.as_mut()?.next(),
        }
    }
}

/// The shape of `node`, written where an attribute stands, as far as its
/// reading looks: the elements of an array left to be walked, and the
/// members of an object as [`ReadingMembers`] holds them.
pub fn reading_shape<'n, N: CompactNode<'n>>(node: N) -> NodeShape<'n, N::Elements, ReadingMembers<'n, N>> {
    node.walk().map_children(|items| items, ReadingMembers::held)
}

/// The shape of `node`, an element of an array written where an attribute
/// stands, as far as its reading looks: an object's members narrowed
/// whatever its size, since an array of many instances keeps the shape of
/// each until its instance is read, and holds no more of each than that.
pub fn element_shape<'n, N: CompactNode<'n>>(node: N) -> NodeShape<'n, N::Elements, ReadingMembers<'n, N>> {
    node.walk().map_children(
        |items| items,
        |members| ReadingMembers::Narrowed(NodeMembers::new(members.filter(|(name, _)| is_read_member(name)).collect())),
    )
}

/// Whether `read_object` reads a member named `name`: the `type`, the value
/// member of a family, or the member holding what a geometry is made of.
fn is_read_member(name: &str) -> bool {
    name == keyword::TYPE_ALIAS
        || AttributeType::ALL.into_iter().any(|family| family.compact_value_key() == name)
        || [GeometryMember::Coordinates, GeometryMember::Geometries]
            .into_iter()
            .any(|member| member.as_str() == name)
}
