//! The Temporal Evolution of one entity as an answer carries it, in either of
//! the two shapes clause 6.3.12 gives it.

use crate::{
    entity_type::EntityTypeValue,
    node_refusal::NodeReadError,
    temporal::{aggregated_entity::AggregatedTemporalEntity, temporal_entity::TemporalEntity},
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat};
use andromeda_ngsi_ld_representation::compact_node::CompactNode;

/// The shape a request asks for a Temporal Evolution in, which its `format`
/// decides (clause 6.3.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvolutionShape {
    /// The instances of each attribute.
    Instances,
    /// The aggregates over them.
    Aggregates,
}

impl EvolutionShape {
    /// The shape an evolution in `format` has.
    #[must_use]
    pub const fn of(format: TemporalFormat) -> EvolutionShape {
        match format {
            TemporalFormat::Normalized | TemporalFormat::TemporalValues => EvolutionShape::Instances,
            TemporalFormat::AggregatedValues | TemporalFormat::GroupedValues => EvolutionShape::Aggregates,
        }
    }
}

/// The Temporal Evolution of one entity in an answer: the sequence of the
/// instances each attribute took over time (clauses 4.5.7 and 4.5.8, whichever
/// of the two representations writes it), or the aggregates over them (clause
/// 4.5.19).
#[derive(Clone, Debug)]
pub enum TemporalBody {
    /// The instances, compacted.
    Evolution(TemporalEntity),
    /// The aggregates.
    Aggregated(AggregatedTemporalEntity),
}

impl TemporalBody {
    /// The Temporal Evolution a compact node is, in whichever of the two shapes
    /// a peer asked for `asked` answered with: the instances of each attribute,
    /// or the aggregates over them.
    ///
    /// The instances are tried first. An aggregated attribute holds no value
    /// member, which an instance requires, so a node with an attribute that one
    /// reads as is never the other. A node without an attribute is both, and is
    /// the one asked for: among aggregates, an entity none of whose attributes
    /// has one. The system times beside its `id` and `type` go, which the
    /// aggregated representation has no place for (clause 4.5.19).
    ///
    /// # Errors
    ///
    /// Returns the refusal of reading the node as instances when it is no
    /// aggregate either.
    pub fn from_node<'n, N: CompactNode<'n>>(node: N, asked: EvolutionShape) -> Result<TemporalBody, NodeReadError> {
        match TemporalEntity::from_node(node) {
            Ok(entity) if asked == EvolutionShape::Aggregates && entity.holds_no_attribute() => {
                Ok(TemporalBody::Aggregated(AggregatedTemporalEntity::without_attributes(entity.id, entity.type_)))
            }
            Ok(entity) => Ok(TemporalBody::Evolution(entity)),
            Err(instances) => AggregatedTemporalEntity::from_node(node).map(TemporalBody::Aggregated).map_err(|_| instances),
        }
    }

    /// The entity's identifier.
    #[must_use]
    pub const fn id(&self) -> &Identifier {
        match self {
            TemporalBody::Evolution(entity) => &entity.id,
            TemporalBody::Aggregated(entity) => &entity.id,
        }
    }

    /// The entity's types.
    #[must_use]
    pub const fn type_(&self) -> &EntityTypeValue {
        match self {
            TemporalBody::Evolution(entity) => &entity.type_,
            TemporalBody::Aggregated(entity) => &entity.type_,
        }
    }
}
