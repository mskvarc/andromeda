//! The processor's compaction, as the read path performs it.
//!
//! This is the reading the walk is held to: the stored document with its
//! attribute-instance system times stripped when the request did not ask for
//! `sysAttrs`, compacted by the processor and read by the compact model
//! without the containers of the context's terms and through the terms it
//! defines for core terms, its expired instances dropped.

use andromeda_jsonld::{
    context_spec::ContextSpec,
    context_terms::context_terms,
    engine::{
        context_compactor::ContextCompactor,
        expanded_document_text::expanded_document_text,
        expanded_text::ExpandedText,
        options::CompactOptions,
        processor::JsonLdEngine,
    },
};
use andromeda_ngsi_ld_lexicon::identifier::IdentifierParseError;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::{
    compact_node::{CompactNode, NodeShape},
    sys_attrs::SysAttrsInclusion,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties;
use chrono::{DateTime, Utc};
use sonic_rs::{Object, Value, ValueRef};

/// The compact entity the processor gives for a stored document, or the
/// rendering of its failure.
pub(crate) async fn processor_entity(
    compactor: &ContextCompactor<'_>,
    stored: &Value,
    id_override: Option<&str>,
    sys_attrs: SysAttrsInclusion,
    now: DateTime<Utc>,
) -> Result<Entity, String> {
    let expanded = match sys_attrs {
        SysAttrsInclusion::Include => sonic_rs::to_vec(stored).expect("the stored document renders"),
        SysAttrsInclusion::Strip => sonic_rs::to_vec(&without_instance_times(stored)).expect("the stripped document renders"),
    };
    let compacted = compactor
        .compact(ExpandedText::Canonical(&expanded), CompactOptions::default())
        .await
        .map_err(|error| error.to_string())?;
    let compacted = compacted.piece();
    let object = match compacted.shape() {
        NodeShape::Array(items) => items.into_iter().next().unwrap_or(compacted),
        NodeShape::Null | NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::String(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => compacted,
    };
    let processed = compactor.processed_context().await.map_err(|error| error.to_string())?;
    let terms = context_terms(processed.active_context());
    let mut entity = <Entity>::from_node(terms.reading().read(object)).map_err(|error| error.to_string())?;
    if let Some(id) = id_override {
        entity.id = id.parse().map_err(|error: IdentifierParseError| error.to_string())?;
    }
    entity.remove_expired_attributes(now);
    Ok(entity)
}

/// The stored document `stored` without the `createdAt` and `modifiedAt` of
/// any attribute instance at any depth, read off the JSON itself rather than
/// through the codec the walk is held to. A value object is left as written.
fn without_instance_times(stored: &Value) -> Value {
    match stored.as_ref() {
        ValueRef::Array(items) => items.iter().map(without_instance_times).collect(),
        ValueRef::Object(members) => {
            let mut kept = Object::new();
            members
                .iter()
                .filter(|(key, _)| *key != properties::CREATED_AT.as_str() && *key != properties::MODIFIED_AT.as_str())
                .for_each(|(key, member)| {
                    kept.insert(key, if key == "@value" { member.clone() } else { without_instance_times(member) });
                });
            Value::from(kept)
        }
        ValueRef::Null | ValueRef::Bool(_) | ValueRef::Number(_) | ValueRef::String(_) => stored.clone(),
    }
}

/// The processor's expansion of `entity` under `spec`, as JSON.
pub(crate) async fn expanded(engine: &JsonLdEngine, entity: &Value, spec: &ContextSpec) -> Value {
    let context = engine.expansion_context(spec).await.expect("the context processes");
    let text = sonic_rs::to_vec(entity).expect("the entity renders");
    let expanded = context.expand_text(engine, &text).await.expect("the entity expands");
    sonic_rs::from_str(&expanded_document_text(expanded)).expect("an expanded document is JSON")
}
