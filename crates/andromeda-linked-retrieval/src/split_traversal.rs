//! The clause 4.5.23 traversal over split Entities (clause 4.3.6.7).
//!
//! The walk is breadth-first under the bounds every traversal has: each Entity is
//! resolved once, a root or a `containedBy` identifier never, and no more levels
//! than `joinLevel` are walked. No holder walks a part of it. An Entity deeper in the
//! graph can be split as well, so each level is assembled here before the next one
//! is read off it.
//!
//! An Entity has one state in the answer, assembled from every holder registered
//! for it by one of its types, and its types are the ones it is stored with and
//! every `objectType` a Relationship crossed declares of it. A Relationship of a
//! deeper level can declare one of an Entity resolved before, which may gain a part
//! by it, and Relationships with the part. The levels after that Entity were then
//! read off less than the whole of it, so the levels are walked again from the roots.
//! That waits until every level has been walked, since each can declare more of the
//! ones before: a chain in which each Entity declares the one it is named by is walked
//! twice, not once for each of its Entities. The types only grow, so this ends, and
//! the source asks no holder twice.
//!
//! Which Relationship may reach an Entity is decided for each one, not for the Entity
//! (clause 4.5.23.1): one without an `objectType` reaches what is stored here, and one
//! with it what is held anywhere. An Entity that is stored here is therefore as far
//! from the roots as the first Relationship naming it, and any other as the first with
//! an `objectType`, whatever a Relationship further away declares of it.

use crate::{
    edge::{LinkedEdge, RemoteEligibility},
    graph::{LinkedGraph, RootEdges},
    join::TraversalBounds,
    split_source::{AssembledLevel, GainedParts, SplitLinkedSource, SplitNodeOf},
};
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, identifier::Identifier};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use indexmap::{IndexMap, IndexSet};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
};

/// One split Entity a level asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitCandidate {
    /// Its identifier.
    pub id: Identifier,
    /// The types the Relationships crossed so far declare it to be of, as the
    /// representation spells them.
    pub declared: Vec<CoercedTerm>,
    /// Whether a Relationship that reaches it here has an `objectType`. Where none has,
    /// it is joined only if the local store holds a part of it, whatever others declare
    /// of it (clause 4.5.23.1).
    pub eligibility: RemoteEligibility,
}

/// The types declared of the Entities named so far.
#[derive(Debug, Default)]
struct Declarations(IndexMap<Identifier, Vec<CoercedTerm>>);

/// What a type declared of an Entity is to those declared of it before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    /// One of them.
    Known,
    /// A further one.
    Anew,
}

impl Declarations {
    /// Take in the types `edge` declares its target to be of.
    fn take_in(&mut self, edge: &LinkedEdge) -> Declared {
        let known = self.0.entry(edge.target.clone()).or_default(); // clone: the types outlive the edge that declares them
        let mut declared = Declared::Known;
        for entity_type in edge.declared.iter() {
            if !known.contains(entity_type) {
                known.push(entity_type.clone()); // clone: the types outlive the edge that declares them
                declared = Declared::Anew;
            }
        }
        declared
    }

    /// The Entity `id` with the types declared of it, reached by Relationships of
    /// `eligibility`.
    fn candidate(&self, id: &Identifier, eligibility: RemoteEligibility) -> SplitCandidate {
        SplitCandidate {
            id: id.clone(),                                        // clone: the candidate outlives the edge that names it
            declared: self.0.get(id).cloned().unwrap_or_default(), // clone: a later Relationship may add to the types
            eligibility,
        }
    }
}

/// The levels, walked once.
struct Walk<N> {
    /// The Entities resolved, level by level.
    nodes: IndexMap<Identifier, N>,
    /// Those of them a Context Source alone holds.
    held_elsewhere: HashSet<Identifier>,
    /// Every edge they name.
    edges: Vec<LinkedEdge>,
    /// The Entities a Relationship declared a type of that a level before it had asked
    /// for them without.
    overtaken: IndexSet<Identifier>,
}

/// Walk from `roots` to every split Linked Entity within `bounds`, each assembled
/// by `source`.
///
/// The graph never holds a root, a `containedBy` identifier or the same identifier
/// twice. An identifier nothing backs is absent, which leaves the Relationship
/// naming it a plain URI, and a holder that did not answer is named among the
/// failures (clause 4.5.23).
///
/// # Errors
///
/// Returns the source's error when the local store cannot be read.
pub async fn traverse_split<S: SplitLinkedSource>(source: &mut S, roots: RootEdges, bounds: &TraversalBounds) -> Result<LinkedGraph<SplitNodeOf<S>>, S::Error> {
    let RootEdges { ids, edges: mut graph_edges } = roots;
    let excluded: HashSet<&Identifier> = bounds.contained_by.iter().chain(&ids).collect();
    let mut declarations = Declarations::default();
    let mut failures: Vec<LinkedResolutionFailure> = Vec::new();
    loop {
        let mut unanswered = Vec::new();
        let Walk {
            nodes,
            held_elsewhere,
            edges,
            overtaken,
        } = walk(source, &graph_edges, &excluded, bounds.depth, &mut declarations, &mut unanswered).await?;
        // The Relationship that declared the type has an `objectType`.
        let overtaken: Vec<SplitCandidate> = overtaken.iter().map(|id| declarations.candidate(id, RemoteEligibility::Eligible)).collect();
        let gained = if overtaken.is_empty() {
            HashSet::new()
        } else {
            let GainedParts { gained, failures } = source.gain_parts(&overtaken).await?;
            unanswered.extend(failures);
            gained
        };
        // A level assembled again can be left without the same part again.
        unanswered.retain(|failure| !failures.contains(failure));
        failures.append(&mut unanswered);
        if gained.is_empty() {
            graph_edges.extend(edges);
            return Ok(LinkedGraph {
                roots: ids,
                nodes,
                held_elsewhere,
                edges: graph_edges,
                failures,
                depth: bounds.depth,
            });
        }
    }
}

/// Walk up to `depth` levels out of `roots`, passing over the `excluded` Entities,
/// each Entity asked for by the types of `declarations`, which the edges crossed add
/// to.
async fn walk<S: SplitLinkedSource>(
    source: &mut S,
    roots: &[LinkedEdge],
    excluded: &HashSet<&Identifier>,
    depth: NonZeroU32,
    declarations: &mut Declarations,
    failures: &mut Vec<LinkedResolutionFailure>,
) -> Result<Walk<SplitNodeOf<S>>, S::Error> {
    let mut nodes = IndexMap::new();
    let mut held_elsewhere = HashSet::new();
    let mut edges: Vec<LinkedEdge> = Vec::new();
    let mut overtaken = IndexSet::new();
    // The Entities asked for, by the Relationships that reached them.
    let mut asked: HashMap<Identifier, RemoteEligibility> = HashMap::new();
    // Where the edges of the level before start, `None` for those of the roots.
    let mut before: Option<usize> = None;
    for _ in 0..depth.get() {
        let crossed = before.map_or(roots, |start| edges.get(start..).unwrap_or_default());
        let mut named: IndexMap<&Identifier, RemoteEligibility> = IndexMap::new();
        for edge in crossed.iter().filter(|edge| !excluded.contains(&edge.target)) {
            let is_settled = nodes.contains_key(&edge.target) || asked.get(&edge.target) == Some(&RemoteEligibility::Eligible);
            if declarations.take_in(edge) == Declared::Anew && is_settled {
                overtaken.insert(edge.target.clone()); // clone: the edges are borrowed for the level alone
            }
            if !is_settled {
                let eligibility = named.entry(&edge.target).or_insert(RemoteEligibility::LocalOnly);
                *eligibility = eligibility.either(edge.eligibility());
            }
        }
        // One that was reached without an `objectType` before, and is not stored here,
        // is asked for again where a Relationship has one.
        named.retain(|id, eligibility| asked.get(*id) != Some(eligibility));
        let candidates: Vec<SplitCandidate> = named.iter().map(|(id, eligibility)| declarations.candidate(id, *eligibility)).collect();
        if candidates.is_empty() {
            break;
        }
        asked.extend(candidates.iter().map(|candidate| (candidate.id.clone(), candidate.eligibility))); // clone: the guard outlives the level
        let AssembledLevel {
            nodes: resolved,
            held_elsewhere: at_sources,
            edges: named,
            failures: unanswered,
        } = source.assemble_level(&candidates).await?;
        before = Some(edges.len());
        nodes.extend(resolved);
        held_elsewhere.extend(at_sources);
        edges.extend(named);
        failures.extend(unanswered);
    }
    Ok(Walk {
        nodes,
        held_elsewhere,
        edges,
        overtaken,
    })
}

#[cfg(test)]
mod tests;
