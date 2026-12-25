//! The traversal, run over a recording source.

use crate::{
    graph::{LinkedGraph, RootEdges},
    join::TraversalBounds,
    test_graph::{Call, FakeSource, Node, Nodes, RemoteAnswer, id, node},
    traversal::traverse,
};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailureKind;
use pretty_assertions::assert_eq;
use std::{num::NonZeroU32, slice::from_ref, time::Duration};
use tokio::time::Instant;

fn level(depth: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(depth)
}

async fn walk(source: &FakeSource, root: &Node, bounds: &TraversalBounds) -> LinkedGraph<Node> {
    traverse(source, RootEdges::of::<Nodes>(from_ref(root)), bounds)
        .await
        .expect("the traversal reads")
}

fn resolved(graph: &LinkedGraph<Node>) -> Vec<&str> {
    graph.nodes.keys().map(Identifier::as_str).collect()
}

fn ids(raw: &[&str]) -> Vec<Identifier> {
    raw.iter().map(|raw| id(raw)).collect()
}

#[tokio::test]
async fn depth_one_resolves_only_the_direct_targets() {
    let source = FakeSource::local([node("B", &[("next", "C")]), node("C", &[])]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B"]);
}

#[tokio::test]
async fn depth_two_resolves_level_by_level_in_encounter_order() {
    let source = FakeSource::local([node("B", &[("next", "D")]), node("C", &[]), node("D", &[])]);
    let graph = walk(&source, &node("A", &[("first", "B"), ("second", "C")]), &TraversalBounds::of(level(2), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C", "urn:ngsi-ld:T:D"]);
}

#[tokio::test]
async fn a_cycle_back_to_a_root_terminates() {
    let source = FakeSource::local([node("B", &[("back", "A")])]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(5), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B"]);
}

#[tokio::test]
async fn a_self_reference_terminates() {
    let source = FakeSource::local([node("B", &[("self", "B")])]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(3), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B"]);
}

/// RFC 3986 section 6.2.2.2: a percent-encoded reserved character is not
/// equivalent to the character, so a target written `x%3A1` names no entity
/// whose identifier spells it `x:1`.
#[tokio::test]
async fn a_percent_encoded_target_resolves_only_the_entity_spelled_the_same() {
    let source = FakeSource::local([node("x:1", &[]), node("y%3A2", &[])]);
    let graph = walk(
        &source,
        &node("A", &[("encoded", "x%3A1"), ("same", "y%3A2")]),
        &TraversalBounds::of(level(1), None),
    )
    .await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:y%3A2"]);
}

/// Clause 4.5.23 `containedBy`: what the client already holds is neither read
/// nor returned.
#[tokio::test]
async fn contained_by_ids_are_neither_read_nor_returned() {
    let source = FakeSource::local([node("B", &[])]);
    let held = ids(&["B"]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(2), Some(&held))).await;
    assert_eq!(resolved(&graph), Vec::<&str>::new());
    assert_eq!(*source.calls(), Vec::new());
}

/// Clause 4.5.23.1: an annotated target the local store does not hold is asked
/// of the remainder, with the levels still to resolve and the ids already held.
#[tokio::test]
async fn an_eligible_local_miss_is_fetched_remotely() {
    let source = FakeSource::local([]).federated([("B", RemoteAnswer::Nodes(vec![node("B", &[])]))]);
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(3), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B"]);
    assert_eq!(
        source.fetches(),
        vec![Call::Fetch {
            id: id("B"),
            depth: 3,
            held: ids(&["A"]),
        }]
    );
}

/// Clause 4.5.23.1: an unannotated target stays a plain URI.
#[tokio::test]
async fn a_local_only_miss_is_left_unresolved_silently() {
    let source = FakeSource::local([]).federated([("B", RemoteAnswer::Nodes(vec![node("B", &[])]))]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(resolved(&graph), Vec::<&str>::new());
    assert!(graph.failures.is_empty(), "{:?}", graph.failures);
    assert_eq!(source.fetches(), Vec::new());
}

#[tokio::test]
async fn a_remote_error_becomes_an_unreachable_failure() {
    let source = FakeSource::local([]).federated([("B", RemoteAnswer::Unreachable)]);
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(1), None)).await;
    let failures: Vec<(&str, LinkedResolutionFailureKind)> = graph.failures.iter().map(|failure| (failure.id.as_str(), failure.kind)).collect();
    assert_eq!(failures, vec![("urn:ngsi-ld:T:B", LinkedResolutionFailureKind::Unreachable)]);
}

/// The sub-graph a holder resolved around a candidate is kept, and not walked
/// again: walking it would spend levels twice.
#[tokio::test]
async fn a_remote_sub_tree_is_kept_but_not_walked_again() {
    let source = FakeSource::local([]).federated([(
        "B",
        RemoteAnswer::Nodes(vec![node("B", &[("next", "C")]).annotated(), node("C", &[("next", "D")]).annotated()]),
    )]);
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(2), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C"]);
    assert!(
        !source.calls().contains(&Call::Read(ids(&["C"]))),
        "the holder's extra entity is never read: {:?}",
        source.calls()
    );
    assert_eq!(source.fetches().len(), 1);
}

#[tokio::test]
async fn a_remote_answer_holding_an_already_held_id_is_dropped() {
    let source = FakeSource::local([]).federated([("B", RemoteAnswer::Nodes(vec![node("B", &[]), node("A", &[])]))]);
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(2), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B"]);
}

#[tokio::test]
async fn a_non_federating_source_never_fetches_remotely() {
    let source = FakeSource::local([])
        .federated([("B", RemoteAnswer::Nodes(vec![node("B", &[])]))])
        .without_federation();
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(resolved(&graph), Vec::<&str>::new());
    assert_eq!(source.fetches(), Vec::new());
}

/// Within one level the local store's answers come first, whatever order the
/// candidates were named in.
#[tokio::test]
async fn local_answers_precede_remote_answers_within_a_level() {
    let source = FakeSource::local([node("B", &[]), node("D", &[])]).federated([("C", RemoteAnswer::Nodes(vec![node("C", &[])]))]);
    let root = node("A", &[("first", "B"), ("second", "C"), ("third", "D")]).annotated();
    let graph = walk(&source, &root, &TraversalBounds::of(level(1), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:D", "urn:ngsi-ld:T:C"]);
}

#[tokio::test]
async fn every_edge_records_its_entity() {
    let source = FakeSource::local([node("B", &[("next", "C")]), node("C", &[])]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(2), None)).await;
    let edges: Vec<(&str, &str)> = graph.edges.iter().map(|edge| (edge.from.as_str(), edge.target.as_str())).collect();
    assert_eq!(edges, vec![("urn:ngsi-ld:T:A", "urn:ngsi-ld:T:B"), ("urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C")]);
}

#[tokio::test]
async fn a_subgraph_holder_is_asked_for_the_remaining_depth() {
    let source = FakeSource::local([]).federated([("B", RemoteAnswer::Nodes(vec![node("B", &[("next", "C")]), node("C", &[])]))]);
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(3), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C"]);
    let depths: Vec<u32> = source
        .fetches()
        .iter()
        .filter_map(|call| match call {
            Call::Fetch { depth, .. } => Some(*depth),
            Call::Read(_) => None,
        })
        .collect();
    assert_eq!(depths, vec![3]);
}

/// A holder that answers for one entity only is asked for that entity, and its
/// Relationships are walked here.
#[tokio::test]
async fn a_single_entity_holder_is_asked_for_one_level_and_walked_here() {
    let source = FakeSource::local([])
        .federated([
            ("B", RemoteAnswer::Nodes(vec![node("B", &[("next", "C")]).annotated()])),
            ("C", RemoteAnswer::Nodes(vec![node("C", &[])])),
        ])
        .single_entity_holders();
    let graph = walk(&source, &node("A", &[("next", "B")]).annotated(), &TraversalBounds::of(level(3), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C"]);
    let fetched: Vec<(Identifier, u32)> = source
        .fetches()
        .into_iter()
        .filter_map(|call| match call {
            Call::Fetch { id, depth, .. } => Some((id, depth)),
            Call::Read(_) => None,
        })
        .collect();
    assert_eq!(fetched, vec![(id("B"), 1), (id("C"), 1)]);
}

/// The edges a level read reports are walked even when the node's own
/// spelling no longer shows them.
#[tokio::test]
async fn the_level_read_edges_are_used_not_the_rendered_nodes() {
    let source = FakeSource::local([node("B", &[("next", "C")]).hiding_its_links(), node("C", &[])]);
    let graph = walk(&source, &node("A", &[("next", "B")]), &TraversalBounds::of(level(2), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:B", "urn:ngsi-ld:T:C"]);
}

/// The root `A` naming the five annotated targets `T1` to `T5`, in order.
fn five_targets() -> Node {
    node("A", &[("l1", "T1"), ("l2", "T2"), ("l3", "T3"), ("l4", "T4"), ("l5", "T5")]).annotated()
}

/// A remainder holding each of `T1` to `T5` alone.
fn five_holders() -> FakeSource {
    FakeSource::local([]).federated(["T1", "T2", "T3", "T4", "T5"].map(|raw| (raw, RemoteAnswer::Nodes(vec![node(raw, &[])]))))
}

const FIVE_RESOLVED: [&str; 5] = [
    "urn:ngsi-ld:T:T1",
    "urn:ngsi-ld:T:T2",
    "urn:ngsi-ld:T:T3",
    "urn:ngsi-ld:T:T4",
    "urn:ngsi-ld:T:T5",
];

/// Five holders answering after 100 ms each are asked at once, so the level
/// takes one delay rather than five.
#[tokio::test(start_paused = true)]
async fn the_remote_targets_of_a_level_are_fetched_at_once() {
    let source = five_holders().answering_after(["T1", "T2", "T3", "T4", "T5"].map(|raw| (raw, 100)));
    let started = Instant::now();
    let graph = walk(&source, &five_targets(), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(started.elapsed(), Duration::from_millis(100));
    assert_eq!(source.peak_fetches(), 5);
    assert_eq!(resolved(&graph), FIVE_RESOLVED);
}

/// The holders answer last-listed first, and the level still reads in
/// candidate order. `T1` and `T2` both answer with an `X`: the one `T1`
/// answered is kept, as a walk asking `T1` first would keep it, though `T2`
/// answered sooner.
#[tokio::test(start_paused = true)]
async fn the_answers_of_a_level_are_folded_in_candidate_order_whichever_arrives_first() {
    let source = FakeSource::local([])
        .federated([
            ("T1", RemoteAnswer::Nodes(vec![node("T1", &[]), node("X", &[]).with_properties(&["fromT1"])])),
            ("T2", RemoteAnswer::Nodes(vec![node("T2", &[]), node("X", &[]).with_properties(&["fromT2"])])),
            ("T3", RemoteAnswer::Nodes(vec![node("T3", &[])])),
        ])
        .answering_after([("T1", 300), ("T2", 200), ("T3", 100)]);
    let root = node("A", &[("l1", "T1"), ("l2", "T2"), ("l3", "T3")]).annotated();
    let graph = walk(&source, &root, &TraversalBounds::of(level(2), None)).await;
    assert_eq!(
        resolved(&graph),
        vec!["urn:ngsi-ld:T:T1", "urn:ngsi-ld:T:X", "urn:ngsi-ld:T:T2", "urn:ngsi-ld:T:T3"]
    );
    let kept = graph
        .nodes
        .get(&id("X"))
        .map(|x| x.properties.iter().map(AttributeName::as_str).collect::<Vec<_>>());
    assert_eq!(kept, Some(vec!["fromT1"]));
}

/// A source carrying two fetches at once runs five 100 ms fetches in three
/// rounds, never more than two at a time.
#[tokio::test(start_paused = true)]
async fn no_more_fetches_of_a_level_run_at_once_than_the_source_carries() {
    let source = five_holders()
        .limited_to(2)
        .answering_after(["T1", "T2", "T3", "T4", "T5"].map(|raw| (raw, 100)));
    let started = Instant::now();
    let graph = walk(&source, &five_targets(), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(source.peak_fetches(), 2);
    assert_eq!(started.elapsed(), Duration::from_millis(300));
    assert_eq!(resolved(&graph), FIVE_RESOLVED);
}

/// Of five targets fetched two at a time, `T1`'s holder fails at once and
/// `T2`'s answers after 500 ms. `T3` to `T5` take the other place in turn and
/// are all in by 300 ms, so the level takes as long as `T2` alone, and only
/// `T1` is reported.
#[tokio::test(start_paused = true)]
async fn a_failing_or_slow_holder_holds_back_no_other_target() {
    let source = FakeSource::local([])
        .federated([
            ("T1", RemoteAnswer::Unreachable),
            ("T2", RemoteAnswer::Nodes(vec![node("T2", &[])])),
            ("T3", RemoteAnswer::Nodes(vec![node("T3", &[])])),
            ("T4", RemoteAnswer::Nodes(vec![node("T4", &[])])),
            ("T5", RemoteAnswer::Nodes(vec![node("T5", &[])])),
        ])
        .limited_to(2)
        .answering_after([("T2", 500), ("T3", 100), ("T4", 100), ("T5", 100)]);
    let started = Instant::now();
    let graph = walk(&source, &five_targets(), &TraversalBounds::of(level(1), None)).await;
    assert_eq!(started.elapsed(), Duration::from_millis(500));
    assert_eq!(
        resolved(&graph),
        vec!["urn:ngsi-ld:T:T2", "urn:ngsi-ld:T:T3", "urn:ngsi-ld:T:T4", "urn:ngsi-ld:T:T5"]
    );
    let failures: Vec<(&str, LinkedResolutionFailureKind)> = graph.failures.iter().map(|failure| (failure.id.as_str(), failure.kind)).collect();
    assert_eq!(failures, vec![("urn:ngsi-ld:T:T1", LinkedResolutionFailureKind::Unreachable)]);
}

/// Every fetch of a level is told the level's whole guard, the root and the
/// other candidates of the level included, but never its own candidate.
#[tokio::test]
async fn every_fetch_of_a_level_is_told_the_guard_but_its_own_candidate() {
    let source = FakeSource::local([]).federated(["B", "C", "D"].map(|raw| (raw, RemoteAnswer::Nodes(vec![node(raw, &[])]))));
    let root = node("A", &[("first", "B"), ("second", "C"), ("third", "D")]).annotated();
    walk(&source, &root, &TraversalBounds::of(level(2), None)).await;
    let mut held: Vec<(Identifier, Vec<Identifier>)> = source
        .fetches()
        .into_iter()
        .filter_map(|call| match call {
            Call::Fetch { id, held, .. } => Some((id, held)),
            Call::Read(_) => None,
        })
        .collect();
    held.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
    assert_eq!(
        held,
        vec![
            (id("B"), ids(&["A", "C", "D"])),
            (id("C"), ids(&["A", "B", "D"])),
            (id("D"), ids(&["A", "B", "C"])),
        ]
    );
}

/// A holder that sends back another candidate of the level, though it was told
/// the requester holds it, is not believed for it: the candidate is the one its
/// own holder answers, whichever of the two answered first.
#[tokio::test(start_paused = true)]
async fn a_holder_answering_another_candidate_of_the_level_leaves_it_to_its_own_holder() {
    let source = FakeSource::local([])
        .federated([
            ("T1", RemoteAnswer::Nodes(vec![node("T1", &[]), node("T2", &[]).with_properties(&["fromT1"])])),
            ("T2", RemoteAnswer::Nodes(vec![node("T2", &[]).with_properties(&["fromT2"])])),
        ])
        .answering_after([("T2", 100)]);
    let root = node("A", &[("l1", "T1"), ("l2", "T2")]).annotated();
    let graph = walk(&source, &root, &TraversalBounds::of(level(1), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:T1", "urn:ngsi-ld:T:T2"]);
    let kept = graph
        .nodes
        .get(&id("T2"))
        .map(|t2| t2.properties.iter().map(AttributeName::as_str).collect::<Vec<_>>());
    assert_eq!(kept, Some(vec!["fromT2"]));
}

/// Clause 4.5.23.1: a Relationship without an `objectType` retrieves what is stored here
/// alone, so what it looked for in vain stays to be asked for at the first level that
/// declares it. The holder is asked once, and the local store no second time.
#[tokio::test]
async fn an_entity_missed_here_is_fetched_where_a_deeper_level_declares_it() {
    let declaring = |raw, next| {
        let mut node = node(raw, &[("room", "R")]).annotated();
        node.links.extend(next);
        node
    };
    let onward = node("H", &[("next", "I")]).links;
    let source = FakeSource::local([declaring("H", onward), declaring("I", Vec::new())]).federated([("R", RemoteAnswer::Nodes(vec![node("R", &[])]))]);
    let root = node("A", &[("near", "R"), ("hall", "H")]);
    for (depth, reached, reads) in [(1, &["H"][..], 1), (2, &["H", "I", "R"], 2), (3, &["H", "I", "R"], 2)] {
        source.calls().clear();
        let graph = walk(&source, &root, &TraversalBounds::of(level(depth), None)).await;
        let mut found = resolved(&graph);
        found.sort_unstable();
        assert_eq!(found, ids(reached).iter().map(Identifier::as_str).collect::<Vec<_>>(), "{depth} levels");
        let read: Vec<Call> = [ids(&["R", "H"]), ids(&["I"])].into_iter().take(reads).map(Call::Read).collect();
        let fetched = Call::Fetch {
            id: id("R"),
            depth: depth.saturating_sub(1),
            held: ids(&["A", "H", "I"]),
        };
        let asked = if depth == 1 { read } else { [read, vec![fetched]].concat() };
        assert_eq!(*source.calls(), asked, "{depth} levels");
    }
}

/// The holder of X resolves the Room below it. It is not told that the Room is held, which
/// was only missed here, and nobody is asked for the Room again.
#[tokio::test]
async fn a_holder_is_not_told_that_a_missed_entity_is_held() {
    let below = node("X", &[("room", "R")]).annotated();
    let source = FakeSource::local([]).federated([("X", RemoteAnswer::Nodes(vec![below, node("R", &[])]))]);
    let mut root = node("A", &[("near", "R")]);
    root.links.extend(node("A", &[("next", "X")]).annotated().links);
    let graph = walk(&source, &root, &TraversalBounds::of(level(2), None)).await;
    assert_eq!(resolved(&graph), vec!["urn:ngsi-ld:T:X", "urn:ngsi-ld:T:R"]);
    let fetched = Call::Fetch {
        id: id("X"),
        depth: 2,
        held: ids(&["A"]),
    };
    assert_eq!(*source.calls(), [Call::Read(ids(&["R", "X"])), fetched]);
}
