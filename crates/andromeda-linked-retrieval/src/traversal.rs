//! The one clause 4.5.23 traversal every consumer runs.
//!
//! The walk is breadth-first: the entities the roots name are resolved first,
//! then the entities those name, one level at a time. Each level is resolved in
//! two halves: the local store answers for what it holds, and the remainder
//! of the distributed system answers for the `objectType`-annotated ids it does
//! not (clause 4.5.23.1).
//!
//! Whether a target is fetched is decided for the target, and whether a Relationship
//! shows it for the Relationship, so the graph says which of its entities the local
//! store does not hold. A holder that resolves its own sub-graph can answer with an
//! entity this broker stores as well, and no level asked the store for that one. Where a
//! Relationship without an `objectType` names it, the store is asked in the end.
//!
//! Clause 4.5.23.1 asks retrieval to "avoid cascades of an excessive length,
//! duplicates or loops". The visited guard does all three: every identifier is
//! asked for at most once, a root or a `containedBy` identifier is never asked
//! for, and the work is bounded by the number of reachable entities rather than
//! by the client's `joinLevel`. One that Relationships without an `objectType`
//! name is looked for in the local store alone. Where the store does not hold it,
//! the first level that names it with an `objectType` asks the remainder of the
//! system for it, and no holder is told before that it is held.
//!
//! The order is fixed so the same request against the same data always renders
//! the same body: levels in order, and within one level the local store's
//! answers in candidate order before the remote answers in candidate order.
//! Clause 4.5.23 fixes what the result holds, not the order its I/O runs in,
//! so the holders of one level are asked at once, as many as the source can
//! carry, and their answers are folded in candidate order whichever arrives
//! first.

use crate::{
    candidate::{LinkedCandidate, candidates_of},
    edge::{LinkedEdge, RemoteEligibility},
    graph::{LinkedGraph, RootEdges},
    held::HeldIdentifiers,
    join::TraversalBounds,
    representation::LinkedRepresentation,
    source::{LevelRead, LinkedSource, NodeOf, RemoteReach, RemoteRead},
};
use andromeda_fan_out::bounded::fan_out_unordered;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use futures::StreamExt;
use indexmap::{IndexMap, IndexSet};
use std::{borrow::Cow, collections::HashSet, num::NonZeroU32};

/// One level of the traversal, as resolved.
struct Level<N> {
    /// The level's nodes: local in candidate order, then remote.
    nodes: IndexMap<Identifier, N>,
    /// Those of the nodes the remainder of the system answered.
    remote: Vec<Identifier>,
    /// Every edge those nodes name.
    edges: Vec<LinkedEdge>,
    /// What the level could not resolve.
    failures: Vec<LinkedResolutionFailure>,
}

/// What a traversal does not ask for again.
struct Guard {
    /// The identifiers held or asked for, in traversal order, because they double as
    /// the list of already-held identifiers every remote fetch of a level hands on.
    visited: IndexSet<Identifier>,
    /// Those the local store alone was asked for and does not hold.
    missed: HashSet<Identifier>,
}

impl Guard {
    /// Whether nothing is left to ask for `candidate`: the local store does not hold it,
    /// and no Relationship that reaches it here has an `objectType`.
    fn is_missed(&self, candidate: &LinkedCandidate) -> bool {
        candidate.eligibility == RemoteEligibility::LocalOnly && self.missed.contains(&candidate.id)
    }

    /// What the next level asks for: the targets `edges` name that are not held, but for
    /// the missed ones.
    fn candidates<'e>(&self, edges: impl IntoIterator<Item = &'e LinkedEdge>) -> Vec<LinkedCandidate> {
        let mut candidates = candidates_of(edges, &self.visited);
        candidates.retain(|candidate| !self.is_missed(candidate));
        candidates
    }

    /// Take in `candidates`, the local store holding `stored` of them.
    fn take_in<N>(&mut self, candidates: &[LinkedCandidate], stored: &IndexMap<Identifier, N>) {
        for candidate in candidates {
            // clone: the guard outlives this level's candidates
            let id = candidate.id.clone();
            if candidate.eligibility == RemoteEligibility::LocalOnly && !stored.contains_key(&id) {
                self.missed.insert(id);
            } else {
                self.visited.insert(id);
            }
        }
    }
}

/// Walk from `roots` to every Linked Entity within `bounds`.
///
/// The graph never holds a root, a `containedBy` identifier or the same
/// identifier twice. An identifier nothing backs is simply absent, which
/// leaves the Relationship naming it a plain URI (clause 4.5.23); a remote
/// source that was reachable but unhelpful is named among the failures.
///
/// # Errors
///
/// Returns the source's error when the local store cannot be read.
pub async fn traverse<S: LinkedSource>(source: &S, roots: RootEdges, bounds: &TraversalBounds) -> Result<LinkedGraph<NodeOf<S>>, S::Error> {
    let RootEdges { ids, edges } = roots;
    let mut guard = Guard {
        visited: bounds.contained_by.iter().chain(&ids).cloned().collect(), // clone: the guard owns the ids it excludes
        missed: HashSet::new(),
    };
    let mut candidates = guard.candidates(&edges);
    let mut graph = LinkedGraph {
        roots: ids,
        nodes: IndexMap::new(),
        held_elsewhere: HashSet::new(),
        edges,
        failures: Vec::new(),
        depth: bounds.depth,
    };
    // Those a holder resolved around a candidate, which the local store was not asked for.
    let mut unread: HashSet<Identifier> = HashSet::new();
    let mut remaining = Some(bounds.depth);

    while let Some(depth) = remaining
        && !candidates.is_empty()
    {
        let level = resolve_level(source, &candidates, depth, &mut guard).await?;
        // Everything the level produced, the sub-graph a remote holder resolved
        // around a candidate included, is now held, so no later level asks for
        // it again.
        guard.visited.extend(level.nodes.keys().cloned()); // clone: the guard outlives this level's nodes
        remaining = NonZeroU32::new(depth.get() - 1);
        // Only a candidate's own edges lead further: a remote holder's extra
        // entities were resolved with the depth that holder was given, and
        // walking them again would reach further than `joinLevel` allows. That
        // goes for one that was missed here in the same level too.
        let resolved = candidates.iter().filter(|candidate| !guard.is_missed(candidate));
        let walked: HashSet<&Identifier> = resolved.map(|candidate| &candidate.id).collect();
        let next = match remaining {
            Some(_) => guard.candidates(level.edges.iter().filter(|edge| walked.contains(&edge.from))),
            None => Vec::new(),
        };
        let is_unread = |id: &&Identifier| !walked.contains(id) && !guard.missed.contains(*id);
        unread.extend(level.remote.iter().filter(is_unread).cloned()); // clone: the graph keeps every remote entity's id
        candidates = next;
        graph.nodes.extend(level.nodes);
        graph.held_elsewhere.extend(level.remote);
        graph.edges.extend(level.edges);
        graph.failures.extend(level.failures);
    }
    settle_unread(source, &mut graph, &unread).await?;
    Ok(graph)
}

/// Take out of `held_elsewhere` those of `unread` the local store holds after all. Only
/// a Relationship without an `objectType` depends on it, so the store is asked for the
/// ones such a Relationship names, in one read, and for none where there is none.
async fn settle_unread<S: LinkedSource>(source: &S, graph: &mut LinkedGraph<NodeOf<S>>, unread: &HashSet<Identifier>) -> Result<(), S::Error> {
    let names_an_unread = |edge: &&LinkedEdge| edge.eligibility() == RemoteEligibility::LocalOnly && unread.contains(&edge.target);
    let candidates = candidates_of(graph.edges.iter().filter(names_an_unread), &IndexSet::new());
    if !candidates.is_empty() {
        let stored = source.read_level(&candidates).await?.nodes;
        graph.held_elsewhere.retain(|id| !stored.contains_key(id));
    }
    Ok(())
}

/// Resolve one level from the local store and, for the eligible candidates it
/// does not hold, from the remainder of the system.
///
/// `depth` is the number of levels still to resolve, this one included. `guard` takes in
/// the candidates, and the local store is asked for none it missed before.
async fn resolve_level<S: LinkedSource>(
    source: &S,
    candidates: &[LinkedCandidate],
    depth: NonZeroU32,
    guard: &mut Guard,
) -> Result<Level<NodeOf<S>>, S::Error> {
    let unread = if candidates.iter().any(|candidate| guard.missed.contains(&candidate.id)) {
        let unread = candidates.iter().filter(|candidate| !guard.missed.contains(&candidate.id));
        Cow::Owned(unread.cloned().collect::<Vec<_>>()) // clone: the local store is asked for a part of the level
    } else {
        Cow::Borrowed(candidates)
    };
    let LevelRead { nodes, edges } = if unread.is_empty() {
        LevelRead {
            nodes: IndexMap::new(),
            edges: Vec::new(),
        }
    } else {
        source.read_level(&unread).await?
    };
    guard.take_in(candidates, &nodes);
    let visited = &guard.visited;
    let mut level = Level {
        nodes,
        remote: Vec::new(),
        edges,
        failures: Vec::new(),
    };
    let Some(limit) = source.remote_fetch_limit() else {
        return Ok(level);
    };
    // No remote answer brings in another candidate that goes out: the guard
    // names each of them, and a fold drops what the guard names. Which
    // candidates go out is settled by the local read alone.
    let remote = candidates
        .iter()
        .filter(|candidate| candidate.eligibility != RemoteEligibility::LocalOnly && !level.nodes.contains_key(&candidate.id))
        .enumerate();
    // A holder answering slowly holds one place and no more, so the answers
    // are gathered as they arrive and put back in candidate order after.
    let mut reads: Vec<(usize, &LinkedCandidate, RemoteRead<NodeOf<S>>)> = fan_out_unordered(remote, limit.get(), |(position, candidate)| async move {
        (position, candidate, fetch_candidate(source, candidate, depth, visited).await)
    })
    .collect()
    .await;
    reads.sort_unstable_by_key(|(position, _, _)| *position);
    for (_, candidate, read) in reads {
        fold_remote::<S::Representation>(read, candidate, visited, &mut level);
    }
    Ok(level)
}

/// Ask the remainder of the system for one candidate of a level whose guard
/// is `visited`: how far its holder resolves, then the candidate itself to
/// that depth.
async fn fetch_candidate<S: LinkedSource>(source: &S, candidate: &LinkedCandidate, depth: NonZeroU32, visited: &IndexSet<Identifier>) -> RemoteRead<NodeOf<S>> {
    // A holder that resolves its own sub-graph is asked for the whole
    // remaining depth in one round trip; one that answers for the entity
    // alone is asked for it alone, and its edges join the next level here.
    let asked = match source.remote_reach(candidate).await {
        RemoteReach::Subgraph => depth,
        RemoteReach::SingleEntity => NonZeroU32::MIN,
    };
    // The candidate is already in the guard; the holder is told about
    // everything except the entity it is asked for.
    source.fetch_remote(candidate, asked, HeldIdentifiers::new(visited, &candidate.id)).await
}

/// Fold what a remote holder answered into the level it belongs to.
///
/// Whatever it returns that the requester already holds is dropped, with the
/// edges it names: `containedBy` keeps those out of the result.
fn fold_remote<R: LinkedRepresentation>(read: RemoteRead<R::Node>, candidate: &LinkedCandidate, visited: &IndexSet<Identifier>, level: &mut Level<R::Node>) {
    let RemoteRead { nodes, edges, failures } = read;
    let mut kept: HashSet<Identifier> = HashSet::new();
    for node in nodes {
        let Some(id) = R::identifier(&node) else {
            continue;
        };
        if (id != candidate.id && visited.contains(&id)) || level.nodes.contains_key(&id) {
            continue;
        }
        kept.insert(id.clone()); // clone: the edge filter outlives the insertion
        level.remote.push(id.clone()); // clone: the level keys its nodes by it too
        level.nodes.insert(id, node);
    }
    level.edges.extend(edges.into_iter().filter(|edge| kept.contains(&edge.from)));
    level.failures.extend(failures);
}

#[cfg(test)]
mod tests;
