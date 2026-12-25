//! The traversal of split Entities, run over a recording source.

use crate::{
    edge::RemoteEligibility,
    graph::{LinkedGraph, RootEdges},
    join::TraversalBounds,
    representation::LinkedRepresentation,
    split_source::{AssembledLevel, GainedParts, SplitLinkedSource},
    split_traversal::{SplitCandidate, traverse_split},
    test_graph::{Node, Nodes, id, node},
};
use andromeda_ngsi_ld_lexicon::{coerced_term::CoercedTerm, identifier::Identifier};
use andromeda_ngsi_ld_representation::linked_resolution_failure::{LinkedResolutionFailure, LinkedResolutionFailureKind};
use indexmap::IndexMap;
use pretty_assertions::assert_eq;
use std::{
    collections::{HashMap, HashSet},
    future::ready,
    num::NonZeroU32,
    slice::from_ref,
};

/// One holder's part of an entity.
struct Part {
    /// The part.
    node: Node,
    /// The type a Relationship has to declare for the holder to be asked, `None` for
    /// the part of the local store.
    led_to_by: Option<&'static str>,
}

/// The part of the local store.
fn stored(node: Node) -> Part {
    Part { node, led_to_by: None }
}

/// A part a holder registered for `entity_type` has.
fn at_source(node: Node, entity_type: &'static str) -> Part {
    Part {
        node,
        led_to_by: Some(entity_type),
    }
}

/// A source assembling entities of fixed parts, noting each level it is asked for.
#[derive(Default)]
struct Assembler {
    /// The parts.
    parts: Vec<Part>,
    /// The identifiers of the entities whose holders never answer.
    silent: Vec<Identifier>,
    /// The entities of each level asked for, each with the types declared of it.
    asked: Vec<Vec<(Identifier, Vec<String>)>>,
    /// How many parts each entity was assembled from.
    assembled: HashMap<Identifier, usize>,
}

impl Assembler {
    /// The parts the holders the types declared of `candidate` lead to have of it, none
    /// where no Relationship with a type reaches one that is not stored.
    fn parts_of(&self, candidate: &SplitCandidate) -> Vec<Node> {
        let leads = |part: &&Part| {
            part.led_to_by
                .is_none_or(|led| candidate.declared.iter().map(CoercedTerm::as_str).any(|declared| declared == led))
        };
        let of_it = || self.parts.iter().filter(|part| part.node.id == candidate.id);
        let is_reached = candidate.eligibility == RemoteEligibility::Eligible || of_it().any(|part| part.led_to_by.is_none());
        of_it().filter(leads).filter(|_| is_reached).map(|part| part.node.clone()).collect()
    }
}

impl SplitLinkedSource for Assembler {
    type Representation = Nodes;
    type Error = LinkedResolutionFailureKind;

    fn assemble_level(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<AssembledLevel<Node>, LinkedResolutionFailureKind>> + Send {
        let declared = |candidate: &SplitCandidate| candidate.declared.iter().map(|declared| declared.as_str().to_owned()).collect();
        self.asked
            .push(candidates.iter().map(|candidate| (candidate.id.clone(), declared(candidate))).collect());
        let mut level = AssembledLevel {
            nodes: IndexMap::new(),
            held_elsewhere: HashSet::new(),
            edges: Vec::new(),
            failures: Vec::new(),
        };
        for candidate in candidates {
            let parts = self.parts_of(candidate);
            self.assembled.insert(candidate.id.clone(), parts.len());
            let whole = parts.into_iter().reduce(|mut whole, part| {
                whole.links.extend(part.links);
                whole
            });
            if self.silent.contains(&candidate.id) {
                level.failures.push(LinkedResolutionFailure::unreachable(&candidate.id, &"no response"));
            }
            if let Some(whole) = whole {
                Nodes::edges(&whole, &mut level.edges);
                if self
                    .parts
                    .iter()
                    .filter(|part| part.node.id == candidate.id)
                    .all(|part| part.led_to_by.is_some())
                {
                    level.held_elsewhere.insert(candidate.id.clone());
                }
                level.nodes.insert(candidate.id.clone(), whole);
            }
        }
        ready(Ok(level))
    }

    fn gain_parts(&mut self, candidates: &[SplitCandidate]) -> impl Future<Output = Result<GainedParts, LinkedResolutionFailureKind>> + Send {
        let gained = candidates
            .iter()
            .filter(|candidate| self.parts_of(candidate).len() > self.assembled.get(&candidate.id).copied().unwrap_or_default());
        ready(Ok(GainedParts {
            gained: gained.map(|candidate| candidate.id.clone()).collect(),
            failures: Vec::new(),
        }))
    }
}

async fn walk(source: &mut Assembler, root: &Node, level: u32, contained_by: &[Identifier]) -> LinkedGraph<Node> {
    let bounds = TraversalBounds::of(NonZeroU32::new(level), Some(contained_by));
    traverse_split(source, RootEdges::of::<Nodes>(from_ref(root)), &bounds)
        .await
        .expect("the traversal reads")
}

/// The entities resolved, each with those it names.
fn resolved(graph: &LinkedGraph<Node>) -> Vec<(String, Vec<String>)> {
    let short = |id: &Identifier| id.as_str().trim_start_matches("urn:ngsi-ld:T:").to_owned();
    let named = |node: &Node| node.links.iter().map(|link| short(&link.target)).collect();
    graph.nodes.iter().map(|(id, node)| (short(id), named(node))).collect()
}

fn entry(raw: &str, named: &[&str]) -> (String, Vec<String>) {
    (raw.to_owned(), named.iter().map(|named| (*named).to_owned()).collect())
}

fn asked(raw: &str, declared: &[&str]) -> (Identifier, Vec<String>) {
    (id(raw), declared.iter().map(|declared| (*declared).to_owned()).collect())
}

/// Each level is read off the whole of the one before, so the part of a holder leads
/// on as the stored one does.
#[tokio::test]
async fn each_level_is_assembled_before_the_next_is_read_off_it() {
    let mut source = Assembler {
        parts: vec![
            stored(node("B", &[("next", "C")])),
            at_source(node("B", &[("next", "D")]).declaring("Floor"), "Room"),
            stored(node("C", &[])),
            at_source(node("D", &[("next", "E")]), "Floor"),
            stored(node("E", &[])),
        ],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B")]).declaring("Room"), 2, &[]).await;
    assert_eq!(resolved(&graph), [entry("B", &["C", "D"]), entry("C", &[]), entry("D", &["E"])]);
    assert_eq!(graph.held_elsewhere, HashSet::from([id("D")]), "the store holds a part of B");
    assert_eq!(source.asked, [vec![asked("B", &["Room"])], vec![asked("C", &[]), asked("D", &["Floor"])]]);
}

/// Clause 4.5.23: a root and what the client holds are neither read nor returned, and
/// an entity named twice in a level is asked for once, by the types of both.
#[tokio::test]
async fn an_entity_is_asked_for_once_and_one_already_held_never() {
    let mut root = node("A", &[("own", "A"), ("held", "X"), ("next", "B")]).declaring("Room");
    root.links.extend(node("A", &[("other", "B"), ("bare", "B")]).declaring("Hall").links);
    let mut source = Assembler {
        parts: vec![stored(node("B", &[("back", "A"), ("own", "B"), ("held", "X")]))],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &root, 3, &[id("X")]).await;
    assert_eq!(resolved(&graph), [entry("B", &["A", "B", "X"])]);
    assert_eq!(source.asked, [vec![asked("B", &["Room", "Hall"])]]);
}

/// Entity C declares B, which was resolved as a Room, to be a Hall as well. B gains the
/// part of the holder registered for Halls, and what that part names is one level
/// away from B and not from C.
#[tokio::test]
async fn an_entity_declared_of_a_further_type_deeper_in_the_graph_is_assembled_anew() {
    let mut source = Assembler {
        parts: vec![
            stored(node("B", &[("next", "C")])),
            stored(node("C", &[("back", "B")]).declaring("Hall")),
            at_source(node("B", &[("wing", "D")]), "Hall"),
            stored(node("D", &[])),
        ],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B")]).declaring("Room"), 3, &[]).await;
    assert_eq!(resolved(&graph), [entry("B", &["C", "D"]), entry("C", &["B"]), entry("D", &[])]);
    assert_eq!(graph.edges.len(), 4, "each edge once: {:?}", graph.edges);
}

/// Without a further level the Relationships of C are not crossed, so what they
/// declare is nothing the answer shows.
#[tokio::test]
async fn a_relationship_past_the_last_level_declares_nothing() {
    let mut source = Assembler {
        parts: vec![
            stored(node("B", &[("next", "C")])),
            stored(node("C", &[("back", "B")]).declaring("Hall")),
            at_source(node("B", &[("wing", "D")]), "Hall"),
        ],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B")]), 1, &[]).await;
    assert_eq!(resolved(&graph), [entry("B", &["C"])]);
    assert_eq!(source.asked, [vec![asked("B", &[])]]);
}

/// A holder that does not answer leaves the parts there are.
#[tokio::test]
async fn an_entity_whose_holder_is_silent_stands_with_its_other_parts_beside_the_failure() {
    let mut source = Assembler {
        parts: vec![stored(node("B", &[]))],
        silent: vec![id("B"), id("C")],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B"), ("other", "C")]).annotated(), 1, &[]).await;
    assert_eq!(resolved(&graph), [entry("B", &[])]);
    let failed: Vec<&Identifier> = graph.failures.iter().map(|failure| &failure.id).collect();
    assert_eq!(failed, [&id("B"), &id("C")]);
}

/// Entity C declares B a Hall, and a holder of Halls has a part of it, so its level is
/// assembled twice. The holder of X is silent both times.
#[tokio::test]
async fn a_level_assembled_again_reports_a_silent_holder_once() {
    let mut source = Assembler {
        parts: vec![
            stored(node("B", &[("next", "C")])),
            stored(node("C", &[("back", "B")]).declaring("Hall")),
            at_source(node("B", &[]), "Hall"),
        ],
        silent: vec![id("X")],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B"), ("other", "X")]).declaring("Room"), 3, &[]).await;
    assert_eq!(source.asked.len(), 4);
    let failed: Vec<&Identifier> = graph.failures.iter().map(|failure| &failure.id).collect();
    assert_eq!(failed, [&id("X")]);
}

/// Entity C declares B a Hall, and no holder of Halls has a part of it. Nothing was read
/// off less than the whole of B, so no level is walked again.
#[tokio::test]
async fn a_type_that_leads_to_no_further_part_walks_no_level_again() {
    let mut source = Assembler {
        parts: vec![stored(node("B", &[("next", "C")])), stored(node("C", &[("back", "B")]).declaring("Hall"))],
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("A", &[("next", "B")]).declaring("Room"), 3, &[]).await;
    assert_eq!(resolved(&graph), [entry("B", &["C"]), entry("C", &["B"])]);
    assert_eq!(source.asked, [vec![asked("B", &["Room"])], vec![asked("C", &[])]]);
}

/// Entity A declares X a Room, and nobody has a Room X. Y, which A names too, declares it
/// a Hall, and a holder of Halls has it. The Relationship of A may reach what is held
/// anywhere, so X is one level away and Z, which it names, two.
#[tokio::test]
async fn an_entity_found_by_a_further_type_is_as_far_as_the_first_relationship_with_a_type() {
    let mut source = Assembler {
        parts: vec![
            stored(node("Y", &[("back", "X")]).declaring("Hall")),
            at_source(node("X", &[("next", "Z")]), "Hall"),
            stored(node("Z", &[])),
        ],
        ..Assembler::default()
    };
    let mut root = node("A", &[("next", "X")]).declaring("Room");
    root.links.extend(node("A", &[("other", "Y")]).links);
    let graph = walk(&mut source, &root, 2, &[]).await;
    assert_eq!(resolved(&graph), [entry("X", &["Z"]), entry("Y", &["X"]), entry("Z", &[])]);
}

/// Clause 4.5.23.1: "Only Relationships targeting a locally stored Entity or Relationships
/// annotated with an objectType" are retrievable. Entity A names X without a type, and Y,
/// which declares X a Room. Where a holder of Rooms alone has X, it is two levels away
/// and Z, which it names, three. Where it is stored here too, it is one level away with
/// its part at the holder, and Z two.
#[tokio::test]
async fn an_entity_is_as_far_away_as_the_relationship_that_may_reach_it() {
    let at_holder = || at_source(node("X", &[("next", "Z")]), "Room");
    let beside = |further: Vec<Part>| {
        let mut parts = vec![stored(node("Y", &[("room", "X")]).declaring("Room")), stored(node("Z", &[]))];
        parts.extend(further);
        Assembler { parts, ..Assembler::default() }
    };
    let root = node("A", &[("bare", "X"), ("other", "Y")]);
    let (alone, two, three) = (
        || beside(vec![at_holder()]),
        [entry("Y", &["X"]), entry("X", &["Z"])],
        [entry("Y", &["X"]), entry("X", &["Z"]), entry("Z", &[])],
    );
    assert_eq!(resolved(&walk(&mut alone(), &root, 1, &[]).await), two[..1]);
    assert_eq!(resolved(&walk(&mut alone(), &root, 2, &[]).await), two);
    assert_eq!(resolved(&walk(&mut alone(), &root, 3, &[]).await), three);

    let mut stored_too = beside(vec![stored(node("X", &[])), at_holder()]);
    let graph = walk(&mut stored_too, &root, 2, &[]).await;
    assert_eq!(resolved(&graph), [entry("X", &["Z"]), entry("Y", &["X"]), entry("Z", &[])]);
}

/// Entity 1 names 2, and so on, and each declares the one naming it of a type of its
/// own, and a holder has a part of the first four by it. All of them are overtaken by one
/// walk together.
#[tokio::test]
async fn a_chain_whose_entities_declare_the_one_before_is_walked_twice() {
    const LENGTH: u32 = 20;
    let entity = |n: u32| {
        let (next, back) = ((n + 1).to_string(), (n - 1).to_string());
        let mut entity = node(&n.to_string(), &[("next", &next)]);
        entity.links.extend(node(&n.to_string(), &[("back", &back)]).declaring(&format!("T{n}")).links);
        stored(entity)
    };
    let part_at_a_holder = |n: u32| at_source(node(&n.to_string(), &[]), ["T2", "T3", "T4", "T5"][n as usize - 1]);
    let mut source = Assembler {
        parts: (1..=LENGTH).map(entity).chain((1..=4).map(part_at_a_holder)).collect(),
        ..Assembler::default()
    };
    let graph = walk(&mut source, &node("0", &[("next", "1")]), LENGTH, &[]).await;
    assert_eq!(graph.nodes.len(), 20);
    assert_eq!(source.asked.len(), 40);
}
