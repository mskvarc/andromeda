//! The port a consumer reads split Linked Entities through: I/O only.
//!
//! Where Entities are split, "the Entity first has to be assembled by the Context
//! Broker" (clause 4.3.6.7), so no holder answers for one, let alone for what it
//! links to. A source assembles the Entities of one level at a time, from the part
//! of its own store and from those of the remainder of the system alike, and tells
//! neither apart. Which Entities a level asks for, and by which types, is the
//! traversal's decision.

use crate::{edge::LinkedEdge, representation::LinkedRepresentation, split_traversal::SplitCandidate};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use indexmap::IndexMap;
use std::{collections::HashSet, future::Future};

/// The node type a source of split Entities assembles.
pub type SplitNodeOf<S> = <<S as SplitLinkedSource>::Representation as LinkedRepresentation>::Node;

/// One level, assembled.
#[derive(Debug)]
pub struct AssembledLevel<N> {
    /// The Entities a holder answered a part of, keyed by identifier in the order
    /// they were asked for.
    pub nodes: IndexMap<Identifier, N>,
    /// Every edge those nodes name.
    pub edges: Vec<LinkedEdge>,
    /// What the remainder of the system left unanswered. An Entity can be among the
    /// nodes all the same, with the parts there are.
    pub failures: Vec<LinkedResolutionFailure>,
}

/// What the types declared of Entities after they were assembled came to.
#[derive(Debug, Default)]
pub struct GainedParts {
    /// Those of the Entities that stand otherwise by them.
    pub gained: HashSet<Identifier>,
    /// What the remainder of the system left unanswered.
    pub failures: Vec<LinkedResolutionFailure>,
}

/// Where one consumer's split Linked Entities are assembled.
pub trait SplitLinkedSource: Send {
    /// How the nodes this source assembles are spelled.
    type Representation: LinkedRepresentation;
    /// Why a read of the local store failed, which fails the whole operation.
    type Error;

    /// Assemble the Entities `candidates` name, each from the part of the local store
    /// and those of the holders the types declared of it lead to.
    ///
    /// A traversal can ask for one again. The source then asks no holder for a part it
    /// answered already.
    fn assemble_level(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<AssembledLevel<SplitNodeOf<Self>>, Self::Error>> + Send;

    /// Ask the holders that types declared of `candidates` since they were assembled
    /// lead to for their parts, and say which of them these change. A type that leads
    /// to no holder, or to none that has a part, changes nothing.
    fn gain_parts(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<GainedParts, Self::Error>> + Send;
}
