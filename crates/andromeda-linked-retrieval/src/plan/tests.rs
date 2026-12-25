//! The plan over the Building graph: `A owner→P`, `A manager→P`,
//! `A locatedIn→C`, `P employer→K`.

use crate::{
    edge::RemoteEligibility,
    graph::{LinkedGraph, RootEdges},
    join::{RetrievingJoin, TraversalBounds},
    narrowing::{list::ListInForce, list_terms::ListTerms, member::MemberRule},
    plan::{InlineCursor, JoinPlan},
    test_graph::{Call, FakeSource, Node, Nodes, RemoteAnswer, graph, id, index, node, term},
    traversal::traverse,
};
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, expanded_projection_term::ExpandedProjectionTerm};
use pretty_assertions::assert_eq;
use std::{num::NonZeroU32, slice::from_ref};

fn building(depth: u32) -> LinkedGraph<Node> {
    graph(
        &[node("A", &[("owner", "P"), ("manager", "P"), ("locatedIn", "C")])],
        vec![
            node("P", &[("employer", "K")]).with_properties(&["name", "email"]),
            node("C", &[]).with_properties(&["name"]),
            node("K", &[]).with_properties(&["name", "size"]),
        ],
        depth,
    )
}

fn keys() -> AttributeIriIndex {
    index(&["owner", "manager", "locatedIn", "employer", "name", "email", "size", "next", "back"])
}

fn leaf(key: &str) -> ExpandedProjectionTerm {
    term(key, Vec::new())
}

fn flat_ids(plan: &JoinPlan<'_, Nodes>) -> Vec<String> {
    match plan {
        JoinPlan::Flat(flat) => flat.linked().map(|linked| linked.id.to_string()).collect(),
        JoinPlan::Inline(_) => panic!("a flat plan was asked for"),
    }
}

fn cursor<'p>(plan: &'p JoinPlan<'_, Nodes>) -> InlineCursor<'p, Nodes> {
    match plan {
        JoinPlan::Inline(inline) => inline.cursor(),
        JoinPlan::Flat(_) => panic!("an inline plan was asked for"),
    }
}

#[test]
fn a_flat_plan_lists_each_reachable_entity_once_in_encounter_order() {
    let (graph, index) = (building(1), keys());
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Flat, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    assert_eq!(flat_ids(&plan), vec!["urn:ngsi-ld:T:P", "urn:ngsi-ld:T:C"]);
}

/// Each Relationship nests its own copy, narrowed by its own group (clause
/// 4.21).
#[test]
fn an_inline_plan_nests_a_copy_per_relationship() {
    let (graph, index) = (building(1), keys());
    let pick = [term("owner", vec![leaf("name")]), term("manager", vec![leaf("email")])];
    let plan = JoinPlan::<Nodes>::new(
        RetrievingJoin::Inline,
        &graph,
        MemberRule::new(ListInForce::Addressed(ListTerms::Pick(&pick)), &index),
    );
    let root = id("A");
    let open = cursor(&plan).open(&root);
    let p = id("P");
    let (_, under_owner) = open.nested("owner", &p, RemoteEligibility::LocalOnly).expect("P nests under owner");
    let (_, under_manager) = open.nested("manager", &p, RemoteEligibility::LocalOnly).expect("P nests under manager");
    assert_eq!(under_owner.rule().list(), ListInForce::Addressed(ListTerms::Pick(&[leaf("name")])));
    assert_eq!(under_manager.rule().list(), ListInForce::Addressed(ListTerms::Pick(&[leaf("email")])));
    assert!(
        open.nested("locatedIn", &id("C"), RemoteEligibility::LocalOnly).is_none(),
        "locatedIn is not returned"
    );
}

/// Clause 4.5.23.1: a target open on the path stays a plain URI.
#[test]
fn an_inline_plan_stops_at_a_loop() {
    let graph = graph(
        &[node("A", &[("next", "B")])],
        vec![node("B", &[("next", "C")]), node("C", &[("back", "B")])],
        3,
    );
    let index = keys();
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Inline, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    let (a, b, c) = (id("A"), id("B"), id("C"));
    let open_a = cursor(&plan).open(&a);
    let (_, at_b) = open_a.nested("next", &b, RemoteEligibility::LocalOnly).expect("B nests under A");
    let open_b = at_b.open(&b);
    let (_, at_c) = open_b.nested("next", &c, RemoteEligibility::LocalOnly).expect("C nests under B");
    assert!(
        at_c.open(&c).nested("back", &b, RemoteEligibility::LocalOnly).is_none(),
        "B is open on the path"
    );
}

/// Clause 4.5.23 `containedBy`: what the client holds is never nested.
#[tokio::test]
async fn an_inline_plan_skips_contained_by_ids() {
    let root = node("A", &[("owner", "P")]);
    let source = FakeSource::local([node("P", &[]).with_properties(&["name"])]);
    let held = [id("P")];
    let graph = traverse(
        &source,
        RootEdges::of::<Nodes>(from_ref(&root)),
        &TraversalBounds::of(NonZeroU32::new(1), Some(&held)),
    )
    .await
    .expect("the traversal reads");
    let index = keys();
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Inline, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    assert!(cursor(&plan).open(&root.id).nested("owner", &held[0], RemoteEligibility::LocalOnly).is_none());
}

#[test]
fn an_inline_plan_keeps_object_order() {
    let graph = graph(&[node("A", &[("owner", "P"), ("owner", "Q")])], vec![node("P", &[]), node("Q", &[])], 1);
    let index = keys();
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Inline, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    let root = id("A");
    let open = cursor(&plan).open(&root);
    let nested: Vec<String> = [id("P"), id("Q")]
        .iter()
        .filter_map(|target| open.nested("owner", target, RemoteEligibility::LocalOnly).map(|(node, _)| node.id.to_string()))
        .collect();
    assert_eq!(nested, vec!["urn:ngsi-ld:T:P", "urn:ngsi-ld:T:Q"]);
}

/// The group `manager{size}` names nothing `P` holds, so that copy is not
/// nested, while `owner`'s is.
#[test]
fn an_emptied_linked_entity_is_not_nested() {
    let (graph, index) = (building(1), keys());
    let pick = [term("owner", vec![leaf("name")]), term("manager", vec![leaf("size")])];
    let plan = JoinPlan::<Nodes>::new(
        RetrievingJoin::Inline,
        &graph,
        MemberRule::new(ListInForce::Addressed(ListTerms::Pick(&pick)), &index),
    );
    let (root, p) = (id("A"), id("P"));
    let open = cursor(&plan).open(&root);
    assert!(open.nested("owner", &p, RemoteEligibility::LocalOnly).is_some());
    assert!(open.nested("manager", &p, RemoteEligibility::LocalOnly).is_none());
}

/// Clause 4.21: in `[owner{name}, manager]` the bare `manager` addresses the
/// root alone, so the copy nested under it is whole.
#[test]
fn an_unaddressed_relationship_nests_its_target_whole() {
    let (graph, index) = (building(1), keys());
    let pick = [term("owner", vec![leaf("name")]), leaf("manager")];
    let plan = JoinPlan::<Nodes>::new(
        RetrievingJoin::Inline,
        &graph,
        MemberRule::new(ListInForce::Addressed(ListTerms::Pick(&pick)), &index),
    );
    let (root, p) = (id("A"), id("P"));
    let open = cursor(&plan).open(&root);
    let (_, under_manager) = open.nested("manager", &p, RemoteEligibility::LocalOnly).expect("P nests under manager");
    assert_eq!(under_manager.rule().list(), ListInForce::Unrestricted);
}

#[test]
fn an_emptied_linked_entity_is_not_appended() {
    let (graph, index) = (building(1), keys());
    let pick = [ExpandedProjectionTerm::Id, term("locatedIn", vec![leaf("size")])];
    let plan = JoinPlan::<Nodes>::new(
        RetrievingJoin::Flat,
        &graph,
        MemberRule::new(ListInForce::Addressed(ListTerms::Pick(&pick)), &index),
    );
    assert_eq!(flat_ids(&plan), Vec::<String>::new());
    assert_eq!(plan.linked_ids().len(), 0);
}

/// Clause 4.5.23.1: a target the local store holds joins whether or not its
/// Relationship carries an `objectType`.
#[tokio::test]
async fn a_local_target_without_object_type_is_planned() {
    let root = node("A", &[("owner", "P")]);
    let source = FakeSource::local([node("P", &[])]);
    let graph = traverse(&source, RootEdges::of::<Nodes>(from_ref(&root)), &TraversalBounds::of(None, None))
        .await
        .expect("the traversal reads");
    let index = keys();
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Flat, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    assert_eq!(flat_ids(&plan), vec!["urn:ngsi-ld:T:P"]);
}

/// The Entities the payload of `roots` lists and those nested one level below the root
/// `under`, by the attribute that nests each.
fn shown(graph: &LinkedGraph<Node>, under: &str, instances: &[(&str, RemoteEligibility)]) -> (Vec<String>, Vec<String>) {
    let index = index(&["near", "room", "floor"]);
    let rule = MemberRule::new(ListInForce::Unrestricted, &index);
    let listed = flat_ids(&JoinPlan::<Nodes>::new(RetrievingJoin::Flat, graph, rule));
    let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Inline, graph, rule);
    let root = id(under);
    let open = cursor(&plan).open(&root);
    let nests = |(attribute, eligibility): &(&str, RemoteEligibility)| open.nested(attribute, &id("R"), *eligibility).map(|_| (*attribute).to_owned());
    (listed, instances.iter().filter_map(nests).collect())
}

/// Sensor 1 names the Room without an `objectType`, and Sensor 2 once without and once
/// with one.
fn sensors() -> [Node; 2] {
    let mut second = node("S2", &[("near", "R")]);
    second.links.extend(node("S2", &[("room", "R")]).annotated().links);
    [node("S1", &[("near", "R")]), second]
}

/// Clause 4.5.23.1: "Only Relationships targeting a locally stored Entity or Relationships
/// annotated with an objectType" are retrievable. What Sensor 2 declares of the Room says
/// nothing for the other Relationships naming it, unless the Room is stored here.
#[tokio::test]
async fn an_entity_a_source_alone_holds_is_nested_where_it_is_declared() {
    let bounds = TraversalBounds::of(NonZeroU32::new(1), None);
    let (bare, declared) = (("near", RemoteEligibility::LocalOnly), ("room", RemoteEligibility::Eligible));
    let at_source = || FakeSource::local([]).federated([("R", RemoteAnswer::Nodes(vec![node("R", &[])]))]);
    for (source, under_bare) in [(at_source(), &[][..]), (FakeSource::local([node("R", &[])]), &["near"])] {
        let graph = traverse(&source, RootEdges::of::<Nodes>(&sensors()), &bounds)
            .await
            .expect("the traversal reads");
        assert_eq!(shown(&graph, "S1", &[bare]).1, under_bare);
        let (listed, nested) = shown(&graph, "S2", &[bare, declared]);
        assert_eq!(listed, ["urn:ngsi-ld:T:R"]);
        assert_eq!(nested, [under_bare, &["room"]].concat());
    }
    let [first, _] = sensors();
    let graph = traverse(&at_source(), RootEdges::of::<Nodes>(from_ref(&first)), &bounds)
        .await
        .expect("the traversal reads");
    assert_eq!(shown(&graph, "S1", &[bare]).0, Vec::<String>::new());
}

/// The holder of the Room answers with the Floor it names without an `objectType`, and the
/// Floor names the Building with one. Neither is shown, since only the Relationship of the
/// Room leads to them. A Floor the store holds as well is shown, and the store is asked for
/// it in one read.
#[tokio::test]
async fn what_a_holder_resolved_is_shown_where_it_is_declared_or_stored() {
    let bounds = TraversalBounds::of(NonZeroU32::new(3), None);
    let below = || {
        let floor = node("F", &[("building", "B")]).annotated();
        RemoteAnswer::Nodes(vec![node("R", &[("floor", "F")]), floor, node("B", &[])])
    };
    for (stored, listed) in [(None, &["R"][..]), (Some(node("F", &[])), &["R", "F", "B"])] {
        let source = FakeSource::local(stored).federated([("R", below())]);
        let root = node("S", &[("room", "R")]).annotated();
        let graph = traverse(&source, RootEdges::of::<Nodes>(from_ref(&root)), &bounds)
            .await
            .expect("the traversal reads");
        let index = index(&["room", "floor", "building"]);
        let plan = JoinPlan::<Nodes>::new(RetrievingJoin::Flat, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
        assert_eq!(flat_ids(&plan), listed.iter().map(|raw| id(raw).to_string()).collect::<Vec<_>>());
        let reads: Vec<Call> = source.calls().iter().filter(|call| matches!(call, Call::Read(_))).cloned().collect();
        assert_eq!(reads, [Call::Read(vec![id("R")]), Call::Read(vec![id("F")])]);
    }
}
