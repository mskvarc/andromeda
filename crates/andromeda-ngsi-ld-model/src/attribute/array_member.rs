//! An array written where an attribute member stands (clause 4.5.2.3): the
//! instances of a multi-attribute, or the value of a concise Property.
//!
//! The elements are walked once to read what the array is, each shaped as it
//! is taken. An array of instances opens with an object; of such an array,
//! the shapes of the elements the structure budget can still record are kept
//! and each instance is read from its shape, and the elements past the budget
//! are checked and dropped, so an array of more instances than the entity
//! value limit admits holds no more than the limit admits. An array opening
//! with anything else holds no instance, and its elements are only checked.

use crate::{
    attribute::structure_budget::{self, Recorded},
    node_refusal::{NodeReadError, NodeRefusal},
};
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_node::{CompactNode, NodeKind, NodeShape},
    concise_reading::{ArrayReading, ArrayRefusal, ArrayTally},
    reading_members::{ReadingMembers, element_shape},
};

/// The shape of a node written where an attribute member stands, as the
/// reading of the member takes it.
pub(crate) type ElementShape<'n, N> = NodeShape<'n, <N as CompactNode<'n>>::Elements, ReadingMembers<'n, N>>;

/// The shape of one element of an array of instances as it is kept for the
/// reading of its instance, which reads no element of an element and walks
/// an object's members again.
pub(crate) type KeptShape<'n, N> = NodeShape<'n, (), ReadingMembers<'n, N>>;

/// What an array written where an attribute member stands is.
pub(crate) enum ArrayMember<I> {
    /// The instances of a multi-attribute, read up to the structure budget.
    Instances(Vec<I>),
    /// The value of a concise Property.
    PropertyValue,
}

/// Read the array of `items` written where an attribute member stands, each
/// element of an array of instances read by `instance` from its shape and
/// recorded as `recorded`.
///
/// # Errors
///
/// Returns the refusal of an array no clause admits, located at the element
/// at fault when one is, and the first refusal of `instance`, located at its
/// element.
pub(crate) fn read_member_array<'n, N: CompactNode<'n>, I>(
    items: N::Elements,
    recorded: Recorded,
    instance: impl FnMut(N, KeptShape<'n, N>) -> Result<I, NodeReadError>,
) -> Result<ArrayMember<I>, NodeReadError> {
    let mut tally = ArrayTally::default();
    let mut kept = Vec::new();
    let mut room = None;
    for item in items {
        let shape = element_shape(item);
        tally.read(&shape).map_err(array_refusal)?;
        let room = *room.get_or_insert_with(|| match item.node_kind() {
            NodeKind::Object => structure_budget::room(item, recorded).unwrap_or(usize::MAX),
            NodeKind::Leaf | NodeKind::Array => 0,
        });
        if kept.len() < room {
            kept.push((item, shape.map_children(drop, |members| members)));
        }
    }
    match tally.reading().map_err(array_refusal)? {
        ArrayReading::Instances => instances(kept, recorded, instance),
        ArrayReading::PropertyValue => Ok(ArrayMember::PropertyValue),
    }
}

/// The instances the shaped elements `shaped` are, read by `instance` and
/// recorded as `recorded` up to the structure budget.
fn instances<'n, N: CompactNode<'n>, I>(
    shaped: Vec<(N, KeptShape<'n, N>)>,
    recorded: Recorded,
    mut instance: impl FnMut(N, KeptShape<'n, N>) -> Result<I, NodeReadError>,
) -> Result<ArrayMember<I>, NodeReadError> {
    shaped
        .into_iter()
        .enumerate()
        .take_while(|(_, (item, _))| !structure_budget::is_spent(*item))
        .map(|(index, (item, shape))| {
            structure_budget::spend(item, recorded);
            instance(item, shape).map_err(|error| error.within_element(index))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(ArrayMember::Instances)
}

/// The refusal of an array no clause admits where an attribute stands,
/// located at the element at fault when one is.
pub(crate) fn array_refusal(refusal: ArrayRefusal) -> NodeReadError {
    match refusal {
        ArrayRefusal::Element { index, refusal } => NodeReadError::from(NodeRefusal::Shape(AttributeNodeFault::of_object(refusal))).within_element(index),
        ArrayRefusal::MixedInstancesAndValues => NodeRefusal::Shape(AttributeNodeFault::MixedInstancesAndValues).into(),
    }
}
