//! Admitting write payloads the way the transport layer does, for tests that
//! drive a write path directly.
//!
//! Every write path accepts only a payload the clause 5.5.4 admission
//! produced, so a test reaches it through the same admission a request does.

use crate::{
    EntityService,
    admitted_write::{AdmittedAttribute, AdmittedEntity, WritePayload},
    batch::admitted_batch::{AdmittedBatch, SubmittedEntity},
    write_kind::{AttributeWriteKind, BatchWriteKind, EntityWriteKind},
};
use andromeda_json_literal::piece::JsonPiece;
use andromeda_jsonld::{
    batch_contexts::BatchContext,
    context_spec::ContextSpec,
    user_context_admission::{AdmittedContext, SubmittedContext, admit_user_context},
};
use andromeda_ngsi_ld_entity::admission::written_families::WrittenFamilies;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    attribute::member_reading::MemberReading,
    entity::{Entity, EntityPatch},
};
use sonic_rs::Value;

/// Admit `context` as a request handler admits the context it was submitted,
/// failing the test when it is refused.
pub(crate) async fn admitted_context(service: &EntityService, context: &ContextSpec) -> AdmittedContext {
    // clone: the admission consumes the spec, and the test keeps its own
    admit_user_context(service.write_admission().engine(), SubmittedContext::from(context.clone()))
        .await
        .expect("the context is admitted")
}

/// Admit an entity-shaped payload for the write `W`, failing the test when it
/// is refused.
pub(crate) async fn admitted_entity<W: EntityWriteKind>(
    service: &EntityService,
    payload: &impl WritePayload<Member = W::Member>,
    context: &ContextSpec,
) -> AdmittedEntity<W> {
    let context = admitted_context(service, context).await;
    service
        .write_admission()
        .admit_entity_write(payload, &context, WrittenFamilies::Final)
        .await
        .expect("the payload is admitted")
}

/// Admit the entity-shaped payload `written`, decoded as the transport decodes
/// it for the write `W`, failing the test when it is refused.
pub(crate) async fn admitted_written<W: EntityWriteKind>(service: &EntityService, written: Value, context: &ContextSpec) -> AdmittedEntity<W> {
    let payload: EntityPatch<W::Member> = sonic_rs::from_value(&written).expect("the payload decodes");
    admitted_entity::<W>(service, &payload, context).await
}

/// Admit an Attribute Fragment written to `attribute` for the write `W`,
/// decoded as the transport decodes it, failing the test when it is refused.
pub(crate) async fn admitted_attribute<'a, W: AttributeWriteKind>(
    service: &EntityService,
    attribute: &'a AttributeName,
    payload: Value,
    context: &ContextSpec,
) -> AdmittedAttribute<'a, W> {
    let context = admitted_context(service, context).await;
    let written = payload.to_string();
    let member = W::Member::from_fragment_node(attribute.as_str(), JsonPiece::new(&written)).expect("the fragment decodes");
    service
        .write_admission()
        .admit_attribute_write::<W>(attribute, &member, &context)
        .await
        .expect("the fragment is admitted")
}

/// Admit a batch's entities for `kind`, failing the test when any is refused.
pub(crate) async fn admitted_batch<W: BatchWriteKind>(
    service: &EntityService,
    kind: W,
    entities: Vec<Entity<W::Member>>,
    context: &ContextSpec,
) -> AdmittedBatch<W> {
    let (admitted, refused) = service
        .write_admission()
        .admit_batch_write(kind, submitted(service, entities, context).await)
        .await;
    assert!(refused.is_empty(), "every entity is admitted: {refused:?}");
    admitted
}

/// Submit each entity as the transport layer does before it admits a batch,
/// every entity read against `context`, admitted once.
pub(crate) async fn submitted<M>(service: &EntityService, entities: Vec<Entity<M>>, context: &ContextSpec) -> Vec<SubmittedEntity<M>> {
    let shared = BatchContext::shared(context.clone());
    let admitted = shared
        .admit_for_request(service.write_admission().engine())
        .await
        .expect("the context is admitted");
    entities
        .into_iter()
        .map(|entity| SubmittedEntity {
            entity,
            context: admitted.clone(),
        })
        .collect()
}
