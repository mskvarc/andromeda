//! Unfolding the simplified temporal representation of a Temporal Evolution
//! (ETSI GS CIM 009 clause 4.5.9) into the instances it stands for, while the
//! evolution is read.
//!
//! An attribute object in that representation holds its family's plural member
//! (`values`, `objects`, `languageMaps`, `vocabs`, `jsons`, `valueLists`,
//! `objectLists`), whose every element is a `[value, instant]` pair. Clause
//! 4.5.9 has the object "only contain" that member; besides it the object
//! carries only its `type`, which names the family. Anything else, a
//! `datasetId` included, is refused.
//!
//! Each pair becomes one instance of the family the object's `type` names:
//! the family's value member holding the pair's value (taken out of the
//! one-member object clause 4.5.9 wraps the value of a `LanguageProperty`, a
//! `JsonProperty` and a `VocabProperty` in), and the pair's instant as
//! `observedAt`. A system time is the broker's to set, so only the
//! `observedAt` axis of a pair is an instant a write carries. The instance is
//! read from those two members alone: the value from the literal it is
//! admitted as once, the instant from the string it is. No text of the
//! instance is written, and no tree of the pairs is built.

use crate::{
    attribute::{
        instance::Attribute,
        structure_budget::{self, Recorded},
    },
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    temporal::{
        pair_node::{PairMember, PairNode},
        plural_member_refusal::PluralMemberRefusal,
    },
};
use andromeda_json_literal::JsonLiteral;
use andromeda_native_stack::on_sufficient_stack;
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::{AttributeType, SimplifiedValueEncoding},
};
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeMembers, NodeShape, compact_member_name::CompactMemberName},
    reading_members::ReadingMembers,
};
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, keyword};
use std::{borrow::Cow, str::FromStr};

/// What is wrong with an attribute object holding its plural member, before
/// the attribute is named.
#[derive(Clone, Copy, Debug)]
enum PairFault<'a> {
    /// It carries this member beside the pairs.
    MemberBesidePairs(&'a str),
    /// The plural member is not an array.
    NotAnArray,
    /// An element is not a two-element array.
    NotAPair,
    /// A wrapped family's value is not wrapped.
    UnwrappedValue,
    /// An `observedAt` is not a string.
    InstantNotAString,
}

/// The family of an attribute object that holds its family's plural member.
/// A plural member written under a term that redefines it is no plural member
/// of the representation: JSON-LD expansion reads it under that term, so the
/// object is read as the instance it is, the member held as written.
pub(crate) fn plural_family<'n, N: CompactNode<'n>>(members: &NodeMembers<'n, N>) -> Option<AttributeType> {
    let family = members.get(keyword::TYPE_ALIAS)?.text()?.parse::<AttributeType>().ok()?;
    let plural = family.temporal_values_key();
    members
        .named()
        .any(|(name, _)| *name == plural && name.redefining_term().is_none())
        .then_some(family)
}

/// Push onto `out` the instances the attribute object `members` of the
/// attribute `attribute` and of `family` stands for, one per pair.
///
/// # Errors
///
/// Returns [`NodeRefusal::PluralMember`] when the object carries another
/// member, its plural member is not an array of pairs, or a pair's value is
/// not in its family's form or its instant not a string, and the refusal of an
/// instance a pair makes.
pub(crate) fn unfold<'n, N: CompactNode<'n>>(
    attribute: &str,
    family: AttributeType,
    members: NodeMembers<'n, N>,
    out: &mut Vec<Attribute>,
) -> Result<(), NodeReadError> {
    let refused = |fault| refusal(attribute, family, fault);
    let plural = family.temporal_values_key();
    let mut pairs = None;
    let mut beside: Option<Cow<'n, str>> = None;
    for (member, node) in members {
        match member.as_ref() {
            keyword::TYPE_ALIAS => {}
            key if key == plural => pairs = Some(node),
            _other => beside = beside.or(Some(member.into_text())),
        }
    }
    let NodeShape::Array(pair_nodes) = pairs.ok_or_else(|| refused(PairFault::NotAnArray))?.shape() else {
        return Err(refused(PairFault::NotAnArray));
    };
    if let Some(member) = &beside {
        return Err(refused(PairFault::MemberBesidePairs(member)));
    }
    for (index, pair) in pair_nodes.into_iter().enumerate() {
        if structure_budget::is_spent(pair) {
            break;
        }
        let within = |error: NodeReadError| error.within_member(plural).within_element(index);
        // A pair becomes an instance of the entity model, as an instance
        // object does, so it is recorded as one.
        out.push(structure_budget::typed_instance(pair, || pair_instance(attribute, family, pair)).map_err(within)?);
    }
    Ok(())
}

/// How a member listing the instances of an attribute was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    /// As an array of instances.
    Array,
    /// As one node, standing for one instance or one simplified attribute
    /// object.
    Single,
}

/// The instances the member written under the attribute name `name` stands
/// for, and how it listed them: its array, or its one object, each simplified
/// attribute object unfolded and each other object read as the instance it
/// is. Every node is shaped once, and read as what `read_as` makes of its
/// shape.
///
/// # Errors
///
/// Returns the refusal of the first element that is neither an instance nor a
/// simplified attribute object, located at the element.
pub(crate) fn instances_of<'n, N: CompactNode<'n>>(
    name: &str,
    node: N,
    read_as: impl Fn(NodeShape<'n, Vec<N>, NodeMembers<'n, N>>) -> NodeShape<'n, Vec<N>, NodeMembers<'n, N>>,
) -> Result<(Vec<Attribute>, Listing), NodeReadError> {
    match node.shape() {
        NodeShape::Array(items) => {
            let shaped = items.into_iter().map(|item| (item, read_as(item.shape())));
            listed_items(name, shaped).map(|instances| (instances, Listing::Array))
        }
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            instances_of_shape(name, node, read_as(shape))
        }
    }
}

/// The instances the member `node` written under the attribute name `name`
/// stands for, shaped as `shape` already, and how it listed them.
///
/// # Errors
///
/// As [`instances_of`].
pub(crate) fn instances_of_shape<'n, N: CompactNode<'n>>(
    name: &str,
    node: N,
    shape: NodeShape<'n, Vec<N>, NodeMembers<'n, N>>,
) -> Result<(Vec<Attribute>, Listing), NodeReadError> {
    match shape {
        NodeShape::Array(items) => listed_items(name, items.into_iter().map(|item| (item, item.shape()))).map(|instances| (instances, Listing::Array)),
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_)) => {
            let mut instances = Vec::new();
            if !structure_budget::is_spent(node) {
                listed_item(name, node, shape, &mut instances).map_err(|error| error.within_element(0))?;
            }
            Ok((instances, Listing::Single))
        }
    }
}

/// The instances the elements of an array written under the attribute name
/// `name` stand for, each element handed over with its shape, read up to the
/// structure budget. No more room is taken for them than the budget leaves
/// for instances.
///
/// # Errors
///
/// As [`instances_of`].
pub(crate) fn listed_items<'n, N: CompactNode<'n>>(
    name: &str,
    shaped: impl IntoIterator<Item = (N, NodeShape<'n, Vec<N>, NodeMembers<'n, N>>)>,
) -> Result<Vec<Attribute>, NodeReadError> {
    let mut shaped = shaped.into_iter().peekable();
    let written = shaped.size_hint().0;
    let room = shaped.peek().and_then(|(item, _)| structure_budget::room(*item, Recorded::TypedInstance));
    let mut instances = Vec::with_capacity(room.map_or(written, |room| room.min(written)));
    for (index, (item, shape)) in shaped.enumerate() {
        if structure_budget::is_spent(item) {
            break;
        }
        listed_item(name, item, shape, &mut instances).map_err(|error| error.within_element(index))?;
    }
    Ok(instances)
}

/// Add to `instances` what the item `item` of a listing, shaped as `shape`,
/// stands for: the instances of a simplified attribute object, each pair
/// recorded as it is read, or the one instance any other node is. The object
/// holding the pairs is no instance, and the count makes nothing of it.
fn listed_item<'n, N: CompactNode<'n>>(
    name: &str,
    item: N,
    shape: NodeShape<'n, Vec<N>, NodeMembers<'n, N>>,
    instances: &mut Vec<Attribute>,
) -> Result<(), NodeReadError> {
    let instance = match shape {
        NodeShape::Object(members) => match plural_family(&members) {
            Some(family) => return unfold(name, family, members, instances),
            None => NodeShape::Object(ReadingMembers::Whole(members)),
        },
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_)) => {
            shape.map_children(|items| items, ReadingMembers::Whole)
        }
    };
    instances.push(structure_budget::typed_instance(item, || Attribute::from_shape(name, item, instance))?);
    Ok(())
}

/// The instance one `[value, instant]` pair of a `family` object stands for:
/// the family's value member, read from the literal the pair's value is
/// admitted as, and `observedAt`, read from the string the pair's instant is.
/// The object's `type` is the family, which the reading takes as given.
fn pair_instance<'n, N: CompactNode<'n>>(attribute: &str, family: AttributeType, pair: N) -> Result<Attribute, NodeReadError> {
    let refused = |fault| refusal(attribute, family, fault);
    let NodeShape::Array(elements) = pair.shape() else {
        return Err(refused(PairFault::NotAPair));
    };
    let [value, instant] = elements.as_slice() else {
        return Err(refused(PairFault::NotAPair));
    };
    let value_member = family.compact_value_key();
    let value = match family.simplified_value_encoding() {
        SimplifiedValueEncoding::Wrapped => {
            let wrapped = match value.shape() {
                NodeShape::Object(members) if members.len() == 1 => members.get(value_member),
                NodeShape::Null
                | NodeShape::Boolean(_)
                | NodeShape::Number(_)
                | NodeShape::String(_)
                | NodeShape::Array(_)
                | NodeShape::Object(_)
                | NodeShape::Geometry(_) => None,
            };
            literal(wrapped.ok_or_else(|| refused(PairFault::UnwrappedValue))?, RefusedMember::Value(family))?
        }
        SimplifiedValueEncoding::Bare => literal(*value, RefusedMember::Value(family))?,
    };
    let NodeShape::String(instant) = instant.shape() else {
        return Err(refused(PairFault::InstantNotAString));
    };
    let [value, observed_at] = &[PairMember::Value(value), PairMember::Instant(instant)];
    on_sufficient_stack(|| {
        Attribute::from_members(
            attribute,
            family,
            [
                (CompactMemberName::Written(Cow::Borrowed(value_member)), PairNode::Held(value)),
                (
                    CompactMemberName::Written(Cow::Borrowed(compact_properties::OBSERVED_AT)),
                    PairNode::Held(observed_at),
                ),
            ],
        )
    })
}

/// The node as a JSON literal of its own, its refusal that of the member
/// `member`.
fn literal<'n, N: CompactNode<'n>>(node: N, member: RefusedMember) -> Result<JsonLiteral, NodeReadError> {
    node.literal().map_err(|source| NodeReadError::from(NodeRefusal::Literal { member, source }))
}

/// The refusal of the attribute `name` of `family` for `fault`.
fn refusal(name: &str, family: AttributeType, fault: PairFault<'_>) -> NodeReadError {
    let named = |raw: &str| AttributeName::from_str(raw).map_err(|source| NodeReadError::from(NodeRefusal::AttributeName(source)));
    let attribute = match named(name) {
        Ok(attribute) => attribute,
        Err(refused) => return refused,
    };
    let refused = match fault {
        PairFault::MemberBesidePairs(member) => match named(member) {
            Ok(member) => PluralMemberRefusal::MemberBesidePairs { attribute, family, member },
            Err(refused) => return refused,
        },
        PairFault::NotAnArray => PluralMemberRefusal::NotAnArray { attribute, family },
        PairFault::NotAPair => PluralMemberRefusal::NotAPair { attribute, family },
        PairFault::UnwrappedValue => PluralMemberRefusal::UnwrappedValue { attribute, family },
        PairFault::InstantNotAString => PluralMemberRefusal::InstantNotAString { attribute, family },
    };
    NodeRefusal::PluralMember(Box::new(refused)).into()
}
