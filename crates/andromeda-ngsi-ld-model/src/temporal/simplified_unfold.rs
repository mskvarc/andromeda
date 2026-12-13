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
//! Each pair becomes one instance: the object's `type`, the
//! family's value member holding the pair's value (taken out of the
//! one-member object clause 4.5.9 wraps the value of a `LanguageProperty`, a
//! `JsonProperty` and a `VocabProperty` in), and the pair's instant as
//! `observedAt`. A system time is the broker's to set, so only the
//! `observedAt` axis of a pair is an instant a write carries. An instance is
//! read from the text of its own, never from a tree of the pairs.

use crate::{
    attribute::{instance::Attribute, structure_budget},
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
    temporal::plural_member_refusal::PluralMemberRefusal,
};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::{AttributeType, SimplifiedValueEncoding},
};
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeMembers, NodeShape};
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
        structure_budget::spend(pair);
        let within = |error: NodeReadError| error.within_member(plural).within_element(index);
        let text = pair_text(attribute, family, pair).map_err(within)?;
        let written = JsonPiece::read(text.as_bytes()).map_err(|source| {
            within(
                NodeRefusal::Member {
                    member: RefusedMember::Value(family),
                    source,
                }
                .into(),
            )
        })?;
        out.push(Attribute::from_node(attribute, written).map_err(within)?);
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
/// is. Every node is shaped once.
///
/// # Errors
///
/// Returns the refusal of the first element that is neither an instance nor a
/// simplified attribute object, located at the element.
pub(crate) fn instances_of<'n, N: CompactNode<'n>>(name: &str, node: N) -> Result<(Vec<Attribute>, Listing), NodeReadError> {
    instances_of_shape(name, node, node.shape())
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
                structure_budget::spend(node);
                listed_item(name, node, shape, &mut instances).map_err(|error| error.within_element(0))?;
            }
            Ok((instances, Listing::Single))
        }
    }
}

/// The instances the elements of an array written under the attribute name
/// `name` stand for, each element handed over with its shape, read up to the
/// structure budget.
///
/// # Errors
///
/// As [`instances_of`].
pub(crate) fn listed_items<'n, N: CompactNode<'n>>(
    name: &str,
    shaped: impl IntoIterator<Item = (N, NodeShape<'n, Vec<N>, NodeMembers<'n, N>>)>,
) -> Result<Vec<Attribute>, NodeReadError> {
    let shaped = shaped.into_iter();
    let mut instances = Vec::with_capacity(shaped.size_hint().0);
    for (index, (item, shape)) in shaped.enumerate() {
        if structure_budget::is_spent(item) {
            break;
        }
        structure_budget::spend(item);
        listed_item(name, item, shape, &mut instances).map_err(|error| error.within_element(index))?;
    }
    Ok(instances)
}

/// Add to `instances` what the item `item` of a listing, shaped as `shape`,
/// stands for: the instances of a simplified attribute object, or the one
/// instance any other node is.
fn listed_item<'n, N: CompactNode<'n>>(
    name: &str,
    item: N,
    shape: NodeShape<'n, Vec<N>, NodeMembers<'n, N>>,
    instances: &mut Vec<Attribute>,
) -> Result<(), NodeReadError> {
    let instance = match shape {
        NodeShape::Object(members) => match plural_family(&members) {
            Some(family) => return unfold(name, family, members, instances),
            None => NodeShape::Object(members),
        },
        shape @ (NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Array(_) | NodeShape::Geometry(_)) => shape,
    };
    instances.push(Attribute::from_shape(name, item, instance)?);
    Ok(())
}

/// The JSON text of the instance one `[value, instant]` pair of a `family`
/// object stands for.
fn pair_text<'n, N: CompactNode<'n>>(attribute: &str, family: AttributeType, pair: N) -> Result<String, NodeReadError> {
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
            literal_text(wrapped.ok_or_else(|| refused(PairFault::UnwrappedValue))?, RefusedMember::Value(family))?
        }
        SimplifiedValueEncoding::Bare => literal_text(*value, RefusedMember::Value(family))?,
    };
    let NodeShape::String(_) = instant.shape() else {
        return Err(refused(PairFault::InstantNotAString));
    };
    let observed_at = literal_text(*instant, RefusedMember::ObservedAt)?;
    Ok(format!(
        r#"{{"{}":"{}","{value_member}":{value},"{}":{observed_at}}}"#,
        keyword::TYPE_ALIAS,
        family.short_name(),
        compact_properties::OBSERVED_AT
    ))
}

/// The JSON text of a node.
fn literal_text<'n, N: CompactNode<'n>>(node: N, member: RefusedMember) -> Result<String, NodeReadError> {
    let literal: JsonLiteral = node.literal().map_err(|source| NodeReadError::from(NodeRefusal::Literal { member, source }))?;
    Ok(literal.to_string())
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
