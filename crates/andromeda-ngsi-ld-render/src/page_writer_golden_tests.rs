//! Pins the bytes a page of members is written as, whole and stopped by its ceiling.

use crate::{
    context::ResponseContext,
    entity_response::EntityBody,
    error::{RenderError, RenderedShape},
    page_ceiling::{PageBound, PageByteCeiling},
    page_writer::{CollectionEnvelope, PageWriter},
    response::ResponseRenderer,
};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_model::entity::Entity;
use pretty_assertions::assert_eq;
use serde::Serialize;

#[derive(Serialize)]
struct Member {
    id: &'static str,
    speed: f64,
    tags: [&'static str; 2],
}

fn building(number: u32) -> Entity {
    sonic_rs::from_str(&format!(
        r#"{{"id":"urn:ngsi-ld:Building:{number}","type":"Building","name":{{"type":"Property","value":"b{number}"}},"location":{{"type":"GeoProperty","value":{{"type":"Point","coordinates":[4.5,52]}}}}}}"#
    ))
    .expect("a Building")
}

fn embedded() -> ResponseContext {
    ResponseContext::Body(JsonLiteral::admit(r#"["https://example.org/ctx.jsonld"]"#).expect("a context"))
}

#[test]
fn golden_page_writer_three_members_in_an_array() {
    let mut page = PageWriter::begin(Vec::new(), CollectionEnvelope::Array, PageBound::Unpaged, 3, RenderedShape::Entity).expect("an open page");
    for (id, speed) in [("urn:a", 1.5), ("urn:b", 20.0), ("urn:c", 0.1)] {
        page.member(&Member {
            id,
            speed,
            tags: ["é", "x\"y"],
        })
        .expect("a written member");
    }
    assert_eq!(
        String::from_utf8(page.finish().expect("a closed page")).expect("UTF-8"),
        r#"[{"id":"urn:a","speed":1.5,"tags":["é","x\"y"]},{"id":"urn:b","speed":20.0,"tags":["é","x\"y"]},{"id":"urn:c","speed":0.1,"tags":["é","x\"y"]}]"#
    );
}

#[test]
fn golden_page_writer_three_members_in_a_feature_collection() {
    let context = JsonLiteral::admit(r#"["https://example.org/ctx.jsonld"]"#).expect("a context");
    let mut page = PageWriter::begin(
        Vec::new(),
        CollectionEnvelope::FeatureCollection { context: Some(&context) },
        PageBound::Unpaged,
        2,
        RenderedShape::GeoJsonFeatureCollection,
    )
    .expect("an open page");
    for id in ["urn:a", "urn:b"] {
        page.member(&Member {
            id,
            speed: 3.0,
            tags: ["", "t"],
        })
        .expect("a written member");
    }
    assert_eq!(
        String::from_utf8(page.finish().expect("a closed page")).expect("UTF-8"),
        r#"{"@context":["https://example.org/ctx.jsonld"],"type":"FeatureCollection","features":[{"id":"urn:a","speed":3.0,"tags":["","t"]},{"id":"urn:b","speed":3.0,"tags":["","t"]}]}"#
    );
}

#[test]
fn golden_entity_pages_of_three_entities() {
    let entities = [building(1), building(2), building(3)];
    let bodies = entities.each_ref().map(|entity| EntityBody::new(entity, None));
    let page_as = |media_type: ResponseMediaType| {
        let mut page = ResponseRenderer::new(media_type, embedded())
            .start_entity_page(Vec::new(), None, PageByteCeiling::new(usize::MAX), bodies.len())
            .expect("an open page");
        for body in &bodies {
            page.push(body).expect("the entity is written");
        }
        String::from_utf8(page.finish().expect("a closed page").1).expect("UTF-8")
    };
    assert_eq!(
        [page_as(ResponseMediaType::JsonLd), page_as(ResponseMediaType::GeoJson)],
        [
            r#"[{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:1","type":"Building","name":{"type":"Property","value":"b1"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}},{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:2","type":"Building","name":{"type":"Property","value":"b2"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}},{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:3","type":"Building","name":{"type":"Property","value":"b3"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}]"#,
            r#"{"@context":["https://example.org/ctx.jsonld"],"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[4.5,52]},"id":"urn:ngsi-ld:Building:1","properties":{"type":"Building","name":{"type":"Property","value":"b1"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}},{"type":"Feature","geometry":{"type":"Point","coordinates":[4.5,52]},"id":"urn:ngsi-ld:Building:2","properties":{"type":"Building","name":{"type":"Property","value":"b2"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}},{"type":"Feature","geometry":{"type":"Point","coordinates":[4.5,52]},"id":"urn:ngsi-ld:Building:3","properties":{"type":"Building","name":{"type":"Property","value":"b3"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}}]}"#,
        ]
    );
}

#[test]
fn golden_entity_pages_stopped_by_their_ceiling_after_the_second_entity() {
    let entities = [building(1), building(2), building(3)];
    let bodies = entities.each_ref().map(|entity| EntityBody::new(entity, None));
    let stopped_as = |media_type: ResponseMediaType| {
        let mut whole = Vec::new();
        let mut page = ResponseRenderer::new(media_type, embedded())
            .start_entity_page(&mut whole, None, PageByteCeiling::new(usize::MAX), 2)
            .expect("an open page");
        for body in &bodies[..2] {
            page.push(body).expect("the entity is written");
        }
        page.finish().expect("a closed page");
        let ceiling = whole.len();
        let mut kept = Vec::new();
        let mut page = ResponseRenderer::new(media_type, embedded())
            .start_entity_page(&mut kept, None, PageByteCeiling::new(ceiling), bodies.len())
            .expect("an open page");
        page.push(&bodies[0]).expect("the first entity fits");
        page.push(&bodies[1]).expect("the second entity fits");
        let refused = page.push(&bodies[2]);
        let Err(RenderError::PageTooLarge(refusal)) = refused else {
            panic!("{media_type:?}: the third entity passes the ceiling: {refused:?}");
        };
        (ceiling, refusal.to_string(), String::from_utf8(kept).expect("UTF-8"))
    };
    assert_eq!(
        [stopped_as(ResponseMediaType::JsonLd), stopped_as(ResponseMediaType::GeoJson)],
        [
            (
                437,
                String::from(
                    "the next part of the page would take it to 654 bytes with 2 of its 3 members written, more than the 437 bytes one page may hold; ask for a smaller limit and follow the next page pointer"
                ),
                String::from(
                    r#"[{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:1","type":"Building","name":{"type":"Property","value":"b1"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}},{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:2","type":"Building","name":{"type":"Property","value":"b2"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}"#
                ),
            ),
            (
                597,
                String::from(
                    "the next part of the page would take it to 850 bytes with 2 of its 3 members written, more than the 597 bytes one page may hold; ask for a smaller limit and follow the next page pointer"
                ),
                String::from(
                    r#"{"@context":["https://example.org/ctx.jsonld"],"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[4.5,52]},"id":"urn:ngsi-ld:Building:1","properties":{"type":"Building","name":{"type":"Property","value":"b1"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}},{"type":"Feature","geometry":{"type":"Point","coordinates":[4.5,52]},"id":"urn:ngsi-ld:Building:2","properties":{"type":"Building","name":{"type":"Property","value":"b2"},"location":{"type":"GeoProperty","value":{"type":"Point","coordinates":[4.5,52]}}}}"#
                ),
            ),
        ]
    );
}
