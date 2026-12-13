//! An attribute written under a term that redefines the core attribute it
//! stands for, made ready for the JSON-LD processor.
//!
//! Such an attribute, at the top of an entity or as a sub-attribute, is held
//! whole as written and expanded by the processor under the term it was
//! written with (clause 5.5.7). The instances it holds are found as the compact
//! model finds those of any attribute member under the request's aliases
//! (clause 4.5.2.3 and its siblings), with their values and their
//! sub-attributes (clause 4.5.6), and each `GeoProperty` value among them is
//! made ready as a held `value` is: a geometry written as a JSON string (clause
//! 4.7.2), bare or as a value object, is held as the geometry object it
//! encodes, at every depth of sub-attributes. The processor then expands that
//! object under the term, its foreign members and `id` named by the term's
//! context as an object's are.
//!
//! An instance holding such a string is held with each member under the name
//! the reading hands it up with, which expands as the name it was written with
//! does, a member written under a redefining term under that term, and every
//! value but the geometry as written. An attribute holding no such string is
//! held exactly as written, and so is a string past the position limit, which
//! the processor's reading refuses as no geometry object.
//!
//! An instance naming no `type` is the family its value member implies, a
//! String `value` a Property's, until a merge fragment holding the attribute
//! is read against the target: clauses 5.5.8 and 5.5.12 keep the type of the
//! attribute a fragment naming none updates, so onto a `GeoProperty` the
//! target holds such an instance is one. Its String is made ready as a
//! `GeoProperty`'s, and the instance is held naming the family it is read as,
//! which the processor's reading then takes.

use crate::{
    attribute::{
        held_geometry::{GeoMember, HeldGeoValue, held_geo_value},
        instance_member::is_sub_attribute,
    },
    node_refusal::{NodeReadError, NodeRefusal, RefusedNode},
    redefined_reading::hold_under,
};
use andromeda_json_literal::{JsonLiteral, admission::JsonLiteralError};
use andromeda_ngsi_ld_lexicon::attribute_type::AttributeType;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeMembers, NodeShape, compact_member_name::CompactMemberName, context_reading::ContextReading},
    concise_reading::{ArrayReading, ObjectReading, read_array, read_object},
    redefined_members::{RedefinedMember, RedefinedMembers},
    redefining_term::RedefiningTerm,
};
use andromeda_ngsi_ld_vocabulary::keyword;
use serde::{Serialize, Serializer};

/// The family an instance naming no `type` is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UntypedInstances {
    /// The family its value member implies (clause 4.5.2.3 and its
    /// siblings).
    Implied,
    /// A `GeoProperty` where its value member implies a Property: the family
    /// of the attribute the target holds, which the fragment updates.
    GeoProperty,
}

/// Hold `member`, an attribute written under `term`, in `held`: each
/// `GeoProperty` value in it written as a clause 4.7.2 string as the geometry
/// object it encodes, everything else as written.
///
/// # Errors
///
/// Returns the refusal of a string that encodes no geometry clause 4.7.1
/// admits, located in the attribute under its core name, and
/// [`NodeRefusal::Redefined`] for a value no JSON literal admits.
#[cold]
pub(crate) fn hold_attribute_under<'n, N: CompactNode<'n>>(held: &mut RedefinedMembers, term: &RedefiningTerm, member: N) -> Result<(), NodeReadError> {
    match prepared_member(term.core(), member, UntypedInstances::Implied).map_err(|error| error.within_member(term.core()))? {
        Some(prepared) => held.hold_under(term, prepared),
        None => hold_under(held, term, member)?,
    }
    Ok(())
}

/// Make `member`, an attribute a merge fragment holds for the JSON-LD
/// processor, ready to update the attribute the target holds as a
/// `GeoProperty`: each instance of it naming no `type` with a String `value`
/// is held as one, naming the family, its String held as the geometry object
/// it encodes, the members read under `reading`, the reading of the request's
/// `@context`.
///
/// # Errors
///
/// Returns the [`RefusedNode`] of a String that encodes no geometry clause
/// 4.7.1 admits, located in the attribute under its core name, and of a value
/// no JSON literal admits.
pub fn hold_untyped_as_geo_property(member: &mut RedefinedMember, reading: ContextReading<'_>) -> Result<(), RefusedNode> {
    let core = member.core();
    let prepared = match prepared_member(core, reading.read(member.value().piece()), UntypedInstances::GeoProperty) {
        Ok(prepared) => prepared,
        Err(error) => {
            let NodeReadError::Refused(refused) = error.within_member(core);
            return Err(refused);
        }
    };
    if let Some(prepared) = prepared {
        member.replace_value(prepared);
    }
    Ok(())
}

/// The attribute member `member`, written for the attribute named
/// `attribute`, with each geometry string of its instances read as the
/// geometry object it encodes; `None` when it holds none.
fn prepared_member<'n, N: CompactNode<'n>>(attribute: &str, member: N, untyped: UntypedInstances) -> Result<Option<JsonLiteral>, NodeReadError> {
    match member.shape() {
        NodeShape::Array(items) => match read_array(items.iter().map(|item| item.shape())) {
            Ok(ArrayReading::Instances) => prepared_instances(attribute, &items, untyped),
            Ok(ArrayReading::PropertyValue) | Err(_) => Ok(None),
        },
        NodeShape::Object(members) => prepared_instance(attribute, &members, untyped),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Geometry(_) => Ok(None),
    }
}

/// The instances `items` of a multi-attribute (clause 4.5.5) as
/// [`prepared_member`] makes them ready; `None` when none holds a geometry
/// string.
fn prepared_instances<'n, N: CompactNode<'n>>(attribute: &str, items: &[N], untyped: UntypedInstances) -> Result<Option<JsonLiteral>, NodeReadError> {
    let prepared = items
        .iter()
        .enumerate()
        .map(|(index, item)| prepared_member(attribute, *item, untyped).map_err(|error| error.within_element(index)))
        .collect::<Result<Vec<_>, _>>()?;
    if prepared.iter().all(Option::is_none) {
        return Ok(None);
    }
    let elements = items
        .iter()
        .zip(prepared)
        .map(|(item, prepared)| prepared.map_or_else(|| item.literal(), Ok))
        .collect::<Result<Vec<_>, _>>()
        .map_err(redefined)?;
    JsonLiteral::admit_value(&elements).map(Some).map_err(redefined)
}

/// The instance whose members are `members`, written for the attribute named
/// `attribute`, with its geometry string and those of its sub-attributes read
/// as the geometry objects they encode, read as `untyped` says when it names
/// no `type`, and then naming the family it is read as; `None` for an object
/// that reads as no instance or holds no geometry string.
fn prepared_instance<'n, N: CompactNode<'n>>(
    attribute: &str,
    members: &NodeMembers<'n, N>,
    untyped: UntypedInstances,
) -> Result<Option<JsonLiteral>, NodeReadError> {
    let Ok(ObjectReading::Instance(implied)) = read_object(members) else {
        return Ok(None);
    };
    let declared = members.contains(keyword::TYPE_ALIAS);
    let family = match (untyped, implied) {
        (UntypedInstances::GeoProperty, AttributeType::Property) if !declared => AttributeType::GeoProperty,
        (UntypedInstances::Implied | UntypedInstances::GeoProperty, implied) => implied,
    };
    let prepared = members
        .named()
        .map(|(name, node)| prepared_instance_member(attribute, family, name, *node))
        .collect::<Result<Vec<_>, _>>()?;
    if prepared.iter().all(Option::is_none) {
        return Ok(None);
    }
    let named = (family != implied)
        .then(|| JsonLiteral::admit_value(family.short_name()).map(|family| (keyword::TYPE_ALIAS, family)))
        .transpose()
        .map_err(redefined)?;
    let written = named
        .into_iter()
        .map(Ok)
        .chain(
            members
                .named()
                .zip(prepared)
                .map(|((name, node), prepared)| Ok((held_key(name), prepared.map_or_else(|| node.literal(), Ok)?))),
        )
        .collect::<Result<Vec<_>, JsonLiteralError>>()
        .map_err(redefined)?;
    JsonLiteral::admit_value(&HeldObject(&written)).map(Some).map_err(redefined)
}

/// The member `name` of an instance of `family` of the attribute named
/// `attribute` made ready: a `GeoProperty` value written as a geometry string
/// as the object it encodes, a sub-attribute as [`prepared_member`] makes it;
/// `None` for any other member, and for one holding no geometry string.
fn prepared_instance_member<'n, N: CompactNode<'n>>(
    attribute: &str,
    family: AttributeType,
    name: &CompactMemberName<'n>,
    node: N,
) -> Result<Option<JsonLiteral>, NodeReadError> {
    if *name == family.compact_value_key() {
        if family != AttributeType::GeoProperty {
            return Ok(None);
        }
        return Ok(match held_geo_value(node, GeoMember::Value)? {
            HeldGeoValue::Geometry(object) => Some(object),
            HeldGeoValue::AsWritten | HeldGeoValue::Oversized => None,
        });
    }
    if is_sub_attribute(attribute, family, name) {
        return prepared_member(name, node, UntypedInstances::Implied).map_err(|error| error.within_member(name));
    }
    Ok(None)
}

/// The key a member of a prepared instance is held under: the term it was
/// written under when that term redefines its core term, else the name the
/// reading hands it up with.
fn held_key<'a>(name: &'a CompactMemberName<'_>) -> &'a str {
    name.redefining_term().map_or_else(|| name.as_str(), |term| term.term().as_str())
}

/// The refusal of a prepared value no JSON literal admits.
fn redefined(source: JsonLiteralError) -> NodeReadError {
    NodeRefusal::Redefined { source: Box::new(source) }.into()
}

/// The members of a prepared instance, each under its key, in written order.
struct HeldObject<'a>(&'a [(&'a str, JsonLiteral)]);

// Hand-written: the members are pairs of a key and the JSON it holds, which no
// derive over a slice of pairs writes as an object.
impl Serialize for HeldObject<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(key, value)| (*key, value)))
    }
}

#[cfg(test)]
mod tests;
