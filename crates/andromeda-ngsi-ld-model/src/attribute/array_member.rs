//! An array written where an attribute member stands (clause 4.5.2.3): the
//! instances of a multi-attribute, or the value of a concise Property. An
//! array of instances opens with an object, so its elements are shaped once
//! and each instance is read from its shape; an array opening with anything
//! else holds no instance, and its elements are only checked.

use crate::{
    attribute::structure_budget,
    node_refusal::{NodeReadError, NodeRefusal},
};
use andromeda_ngsi_ld_representation::{
    attribute_type_validation::AttributeNodeFault,
    compact_node::{CompactNode, NodeKind, NodeMembers, NodeShape},
    concise_reading::{ArrayReading, ArrayRefusal, read_array},
};

/// What an array written where an attribute member stands is.
pub(crate) enum ArrayMember<I> {
    /// The instances of a multi-attribute, read up to the structure budget.
    Instances(Vec<I>),
    /// The value of a concise Property.
    PropertyValue,
}

/// Read the array of `items` written where an attribute member stands, each
/// element of an array of instances read by `instance` from its shape.
///
/// # Errors
///
/// Returns the refusal of an array no clause admits, located at the element
/// at fault when one is, and the first refusal of `instance`, located at its
/// element.
pub(crate) fn read_member_array<'n, N: CompactNode<'n>, I>(
    items: Vec<N>,
    instance: impl FnMut(N, NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> Result<I, NodeReadError>,
) -> Result<ArrayMember<I>, NodeReadError> {
    if items.first().is_some_and(|item| item.node_kind() == NodeKind::Object) {
        let shaped: Vec<_> = items.into_iter().map(|item| (item, item.shape())).collect();
        return match read_array(shaped.iter().map(|(_, shape)| shape)).map_err(array_refusal)? {
            ArrayReading::Instances => instances(shaped, instance),
            ArrayReading::PropertyValue => Ok(ArrayMember::PropertyValue),
        };
    }
    match read_array(items.iter().map(|item| item.shape())).map_err(array_refusal)? {
        ArrayReading::Instances => instances(items.into_iter().map(|item| (item, item.shape())), instance),
        ArrayReading::PropertyValue => Ok(ArrayMember::PropertyValue),
    }
}

/// The instances the shaped elements `shaped` are, read by `instance` up to
/// the structure budget.
fn instances<'n, N: CompactNode<'n>, I>(
    shaped: impl IntoIterator<Item = (N, NodeShape<'n, Vec<N>, NodeMembers<'n, N>>)>,
    mut instance: impl FnMut(N, NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> Result<I, NodeReadError>,
) -> Result<ArrayMember<I>, NodeReadError> {
    shaped
        .into_iter()
        .enumerate()
        .take_while(|(_, (item, _))| !structure_budget::is_spent(*item))
        .map(|(index, (item, shape))| {
            structure_budget::spend(item);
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
