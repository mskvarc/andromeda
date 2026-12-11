//! The previous values a `showChanges` notification reports (clause 5.8.6)
//! hold each JSON literal as written (clauses 4.5.24.2 and 4.6.4), whether
//! the previous state is compacted by the walk or through the processor.

use crate::processor::payload::{
    Rendering,
    cache::{NotificationCompactionCache, NotifiedSource, Reading},
    notified_entity::{NotifiedEntity, WrittenShape},
    selection::Selection,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_query::projection::expanded_projection::ExpandedProjection;
use andromeda_ngsi_ld_render::{notification_entity::StampedInstants, notified_changes::HeldAttributes, structural_projection::StructuralProjection};
use andromeda_ngsi_ld_representation::{response_format::ResponseFormat, sys_attrs::SysAttrsInclusion};
use sonic_rs::{Value, json};

/// The NGSI-LD core namespace.
const NGSI_LD: &str = "https://uri.etsi.org/ngsi-ld/";

/// The default-context namespace.
const DEFAULT_CONTEXT: &str = "https://uri.etsi.org/ngsi-ld/default-context/";

/// The state holding the `JsonProperty` `tickets` and the Property `p` whose
/// values are the JSON literal `literal`, beside a `speed` Property.
fn holding(literal: &Value) -> EntityState {
    let (tickets, p, speed) = (
        format!("{DEFAULT_CONTEXT}tickets"),
        format!("{DEFAULT_CONTEXT}p"),
        format!("{DEFAULT_CONTEXT}speed"),
    );
    let (has_json, has_value) = (format!("{NGSI_LD}hasJSON"), format!("{NGSI_LD}hasValue"));
    let document = json!([{
        "@id": "urn:ngsi-ld:Thing:previous-json",
        "@type": [format!("{DEFAULT_CONTEXT}Thing")],
        (tickets): [{
            "@type": [format!("{NGSI_LD}JsonProperty")],
            (has_json): [{"@type": "@json", "@value": literal}]
        }],
        (p): [{
            "@type": [format!("{NGSI_LD}Property")],
            (has_value): [{"@type": "@json", "@value": literal}]
        }],
        (speed): [{"@type": [format!("{NGSI_LD}Property")], (has_value): [{"@value": 1}]}]
    }]);
    EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
}

/// The contexts the notification is compacted under: the core context, terms
/// for `hasJSON` and `hasValue` typed `@json` with and without `@set`, which
/// the walk decides, and the `@set` terms beside an `@index` container for
/// `speed`, which leaves the Entity to the processor.
fn contexts() -> [(&'static str, ContextSpec); 4] {
    let carriers = |container: Option<&str>| {
        let mut terms = json!({
            "payload": {"@id": format!("{NGSI_LD}hasJSON"), "@type": "@json"},
            "v": {"@id": format!("{NGSI_LD}hasValue"), "@type": "@json"}
        });
        if let Some(container) = container {
            terms["payload"]["@container"] = json!(container);
            terms["v"]["@container"] = json!(container);
        }
        terms
    };
    let mut indexed = carriers(Some("@set"));
    indexed["speed"] = json!({"@id": format!("{DEFAULT_CONTEXT}speed"), "@container": "@index"});
    let body = |context: &Value| ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    [
        ("core", ContextSpec::core_only()),
        ("carriers-set", body(&carriers(Some("@set")))),
        ("carriers", body(&carriers(None))),
        ("carriers-set-indexed", body(&indexed)),
    ]
}

/// The notification of `current` reporting `previous` as its previous state,
/// both compacted under `spec`, written in the normalized format.
async fn notified(engine: &JsonLdEngine, spec: &ContextSpec, previous: &EntityState, current: &EntityState) -> Value {
    let cache = NotificationCompactionCache::default();
    let context = engine.compactor(spec);
    let compactor = EntityCompactor::new(&context);
    let rendering = Rendering {
        cache: &cache,
        engine,
        context: None,
        compactor: &compactor,
    };
    let current_key = rendering.key(NotifiedSource::Notified, Selection::Whole, Reading::AsRecorded, SysAttrsInclusion::Strip);
    let previous_key = rendering.key(NotifiedSource::Previous, Selection::Whole, Reading::AsRecorded, SysAttrsInclusion::Strip);
    let notified = NotifiedEntity {
        entity: rendering.render(&current_key, current).await.expect("the current state compacts"),
        stamped: StampedInstants::default(),
        held: HeldAttributes::Current,
        deleted: None,
        previous: Some(rendering.render(&previous_key, previous).await.expect("the previous state compacts")),
    };
    let projection = ExpandedProjection {
        pick: Vec::new(),
        omit: Vec::new(),
    };
    let shape = WrittenShape {
        format: ResponseFormat::Normalized,
        fallback: None,
        language: None,
    };
    sonic_rs::to_string(&notified.notified(shape, None, StructuralProjection::from(&projection)))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it")
}

/// The Core @context takes precedence in compaction (clause 5.5.7), and its
/// `value` is not typed `@json`: the previous value is the `@json` value
/// object it was written as under every context, the literal inside it as
/// written.
#[tokio::test]
async fn a_previous_json_literal_array_is_notified_as_written_on_both_routes() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let current = holding(&json!(["now"]));
    for literal in [json!([]), json!([1]), json!([[1, 2]]), json!([1, 2]), json!([{"code": "a"}])] {
        let previous = holding(&literal);
        for (name, spec) in contexts() {
            let written = notified(&engine, &spec, &previous, &current).await;
            pretty_assertions::assert_eq!(written["tickets"]["json"], json!(["now"]), "{name}, {literal}");
            pretty_assertions::assert_eq!(written["tickets"]["previousJson"], literal, "{name}, {literal}");
            pretty_assertions::assert_eq!(written["p"]["previousValue"], json!({"@value": literal, "type": "@json"}), "{name}, {literal}");
        }
    }
}
