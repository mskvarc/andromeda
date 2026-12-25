use crate::{
    context::ResponseContext,
    entity_response::{EntityBody, EntityPayload},
    response::ResponseRenderer,
};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_linked_retrieval::{
    graph::{LinkedGraph, RootEdges},
    join::RetrievingJoin,
    narrowing::{list::ListInForce, member::MemberRule},
    plan::JoinPlan,
    representation::LinkedRepresentation,
    typed::TypedEntities,
};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_query::projection::attribute_iri_index::AttributeIriIndex;
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};
use std::{collections::HashSet, num::NonZeroU32, thread};

/// Links in the chain, each nested one level below the one naming it.
const CHAIN: u32 = 2_000;

/// The `index`th entity of the chain, naming the next one through `next`.
fn link(index: u32) -> Entity {
    sonic_rs::from_value(&json!({
        "id": format!("urn:ngsi-ld:Link:{index}"),
        "type": "Link",
        "next": {"type": "Relationship", "object": format!("urn:ngsi-ld:Link:{}", index + 1)}
    }))
    .expect("a chain link decodes")
}

/// The body the root of the chain is written to under `join=inline` with a
/// `joinLevel` reaching its last entity.
fn written_chain() -> Vec<u8> {
    let root = link(0);
    let nodes: Vec<Entity> = (1..=CHAIN).map(link).collect();
    let RootEdges { ids, mut edges } = RootEdges::of::<TypedEntities>([&root]);
    for node in &nodes {
        TypedEntities::edges(node, &mut edges);
    }
    let graph = LinkedGraph {
        roots: ids,
        nodes: nodes.into_iter().map(|node| (node.id.clone(), node)).collect(),
        held_elsewhere: HashSet::new(),
        edges,
        failures: Vec::new(),
        depth: NonZeroU32::new(CHAIN).expect("a positive depth"),
    };
    written(&root, &graph)
}

/// The body `root` is written to under `join=inline` over `graph`.
fn written(root: &Entity, graph: &LinkedGraph<Entity>) -> Vec<u8> {
    let index = AttributeIriIndex::new();
    let JoinPlan::Inline(plan) = JoinPlan::<TypedEntities>::new(RetrievingJoin::Inline, graph, MemberRule::new(ListInForce::Unrestricted, &index)) else {
        panic!("an inline join plans inline");
    };
    let body = EntityBody::new(root, None).with_inline_join(plan.cursor());
    let mut written = Vec::new();
    ResponseRenderer::new(ResponseMediaType::Json, ResponseContext::Absent)
        .with_entities(EntityPayload::Single(body), None)
        .render_into(&mut written)
        .expect("the chain is written");
    written
}

/// Clause 4.5.23.1 decides for each Relationship instance: Room 1, which a context source
/// alone holds, is nested under those with an `objectType`, and Room 2, which is stored
/// here, under every one.
#[test]
fn a_room_a_source_alone_holds_is_nested_under_the_instances_declaring_it() {
    let decoded = |document: &Value| -> Entity { sonic_rs::from_value(document).expect("an entity decodes") };
    let both = ["urn:ngsi-ld:Room:1", "urn:ngsi-ld:Room:2"];
    let root = decoded(&json!({
        "id": "urn:ngsi-ld:Sensor:1",
        "type": "Sensor",
        "near": [
            {"type": "Relationship", "object": both[0]},
            {"type": "Relationship", "object": both[0], "objectType": "Room", "datasetId": "urn:ngsi-ld:Dataset:1"}
        ],
        "beside": {"type": "Relationship", "object": both},
        "within": {"type": "Relationship", "object": both, "objectType": "Room"},
        "past": {"type": "ListRelationship", "objectList": both},
        "planned": {"type": "ListRelationship", "objectList": both, "objectType": "Room"}
    }));
    let nodes = both.map(|id| decoded(&json!({"id": id, "type": "Room"})));
    let RootEdges { ids, edges } = RootEdges::of::<TypedEntities>([&root]);
    let graph = LinkedGraph {
        roots: ids,
        held_elsewhere: HashSet::from([nodes[0].id.clone()]),
        nodes: nodes.into_iter().map(|node| (node.id.clone(), node)).collect(),
        edges,
        failures: Vec::new(),
        depth: NonZeroU32::MIN,
    };
    let written: Value = sonic_rs::from_slice(&written(&root, &graph)).expect("the entity is JSON");

    assert!(written["near"][0].get("entity").is_none());
    pretty_assertions::assert_eq!(written["near"][1]["entity"]["id"], both[0]);
    for (attribute, member, nested) in [
        ("beside", "entity", &both[1..]),
        ("within", "entity", &both),
        ("past", "entityList", &both[1..]),
        ("planned", "entityList", &both),
    ] {
        let rooms = written[attribute][member].as_array().expect("an array of Rooms");
        let rooms: Vec<&str> = rooms.iter().filter_map(|room| room["id"].as_str()).collect();
        pretty_assertions::assert_eq!(rooms, nested, "{attribute}");
    }
}

/// Clause 4.5.23 sets no `joinLevel` cap, so the depth of an inline join is
/// bounded by the data alone: a chain nested far deeper than the thread's
/// stack holds frames for is still written whole.
#[test]
fn a_long_inline_chain_renders_on_a_nearly_exhausted_stack() {
    let written = thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(written_chain)
        .expect("the thread starts")
        .join()
        .expect("the chain is written without exhausting the stack");
    let nested = written.windows(br#""entity":"#.len()).filter(|window| window == br#""entity":"#).count();
    pretty_assertions::assert_eq!(nested, usize::try_from(CHAIN).expect("a small count"));
    let last = format!(r#""id":"urn:ngsi-ld:Link:{CHAIN}""#);
    assert!(written.windows(last.len()).any(|window| window == last.as_bytes()), "the last link is nested");
}
