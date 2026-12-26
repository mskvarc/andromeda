//! What a source answers a forwarded Retrieve Entity, or a forwarded Retrieve Temporal Evolution of an Entity, with (clauses 5.7.1.4, 5.7.3.4 and 4.5.23).
//!
//! Clause 5.7.1.4 merges what the sources return for the requested entity, so only that entity is taken from an answer. A retrieval answers one Entity: an array, or an entity whose `id` is another, carries nothing that belongs to the requested one, and is dropped with a clause 6.3.17 warning (111, a response received in time whose payload cannot be used) naming the source. A retrieval continuing a clause 4.5.23 flat join answers the requested entity and its Linked Entities side by side; the Linked Entities are attached to the entity they were joined for, never merged into it.
//!
//! Clause 5.7.3.4 merges "remote Attribute data for the Entity", so a temporal retrieval is settled alike. One that continues a walk over Linked Entities is answered with them beside the entity, and its caller tells them apart.

use crate::{
    answer_reading::AnswerDocument,
    forwarded_query::client_query::{ClientQuery, TemporalTraversal},
    outcome::{ForwardReadOutcome, ForwardedEntities, ForwardedTemporalEntities},
    source_answer_failure::SourceAnswerFailure,
};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_linked_retrieval::join::RetrievalShape;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use std::mem;
use tracing::warn;

/// What a source answers the retrieval `query` describes, whose `join` travels to it. Only a Retrieve Entity is forwarded as a retrieval, and any other query reads as one entity.
pub(crate) const fn shape_of(query: ClientQuery<'_>) -> RetrievalShape {
    match query {
        ClientQuery::EntityRetrieve { params, .. } => RetrievalShape::of(params.join),
        ClientQuery::EntityQuery(_) | ClientQuery::LinkedEntityQuery(_) | ClientQuery::TemporalQuery(_) | ClientQuery::TemporalRetrieve { .. } => {
            RetrievalShape::Entity
        }
    }
}

/// The document an answer of `shape` is read as. A source not serving the join answers a flat join with the entity alone, so either shape is read for it.
pub(crate) const fn document(shape: RetrievalShape) -> AnswerDocument {
    match shape {
        RetrievalShape::Entity => AnswerDocument::Entity,
        RetrievalShape::EntityBesideLinked => AnswerDocument::Entities,
    }
}

/// Keep of `answer`, an answer of `shape`, only the entity `requested`, the Linked Entities beside it attached to it, and report what does not belong to it.
pub(crate) fn settle(shape: RetrievalShape, requested: &Identifier, answer: &mut ForwardedEntities) {
    let ForwardedEntities {
        registration_id: Some(registration),
        entities,
        warnings,
        ..
    } = answer
    else {
        return;
    };
    let (mut held, others): (Vec<_>, Vec<_>) = mem::take(entities).into_iter().partition(|received| received.state.id() == requested);
    match shape {
        RetrievalShape::Entity => {
            warnings.extend(others.iter().map(|other| other_entity(registration, requested, other.state.id())));
        }
        RetrievalShape::EntityBesideLinked => match held.first_mut() {
            Some(entity) => entity.linked.extend(others),
            None if !others.is_empty() => {
                warn!(%registration, %requested, "context source answered a flat join without the entity it was asked for, which is dropped");
                warnings.push(SourceAnswerFailure::RequestedEntityMissing { registration, requested }.into_warning());
            }
            None => {}
        },
    }
    *entities = held;
}

/// Keep of each answer of `outcome` to the temporal retrieval `query` only the history of the entity it names, and report any other. An answer without it says nothing of how far that history reaches, so where it stops short bounds nothing (clause 6.3.10). The answers to any other query, and to a retrieval continuing a walk over Linked Entities, are left as they are.
pub(crate) fn settle_histories(query: ClientQuery<'_>, outcome: &mut ForwardReadOutcome<ForwardedTemporalEntities>) {
    let ClientQuery::TemporalRetrieve {
        id: requested,
        traversal: TemporalTraversal::WalkedHere,
        ..
    } = query
    else {
        return;
    };
    for ForwardedTemporalEntities {
        registration_id,
        entities,
        warnings,
        partial_pages,
        ..
    } in &mut outcome.results
    {
        let Some(registration) = registration_id else {
            continue;
        };
        let others: Vec<TemporalHistory> = entities.extract_if(.., |history| history.id() != Some(requested)).collect();
        if entities.is_empty() && !others.is_empty() {
            partial_pages.clear();
        }
        warnings.extend(others.iter().filter_map(|other| Some(other_entity(registration, requested, other.id()?))));
    }
}

/// The warning that the source of `registration` answered the retrieval of `requested` with the entity `answered`, whose identifier is logged alone.
fn other_entity(registration: &Identifier, requested: &Identifier, answered: &Identifier) -> NgsiLdWarning {
    warn!(%registration, %requested, %answered, "context source answered a retrieval with another entity, which is dropped");
    SourceAnswerFailure::OtherEntity { registration, requested }.into_warning()
}

#[cfg(test)]
mod tests {
    use crate::{
        answer_reading::{AnswerDocument, received_answer},
        fixed_registration_store::offline_service,
        forwarded_query::client_query::{ClientQuery, TemporalTraversal},
        matched_sources::MatchedSources,
        outcome::{ForwardGetOutcome, ForwardReadOutcome, ForwardedEntities, ForwardedResponse, ForwardedTemporalEntities},
        partial_page::PartialPage,
        retrieval_answer::{document, settle, settle_histories, shape_of},
        source_continuation::SourceContinuation,
    };
    use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_linked_retrieval::join::RetrievalShape;
    use andromeda_ngsi_ld_entity::document::EntityDocument;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_system_times::EntitySystemTimes,
        registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::temporal::TemporalQueryParameters};
    use indexmap::IndexMap;
    use pct::form;
    use sonic_rs::json;
    use std::sync::Arc;

    const REQUESTED: &str = "urn:ngsi-ld:Vehicle:A";

    fn registration() -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "Vehicle"}]}],
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid registration")
    }

    /// What one source answering a retrieval of `REQUESTED` with `body` contributes, settled as `expected`.
    async fn settled(body: &sonic_rs::Value, expected: RetrievalShape) -> ForwardedEntities {
        let registration = registration();
        let outcome = ForwardGetOutcome::Success(ForwardedResponse {
            body: Arc::from(body.to_string().as_bytes()),
            naming: Box::new(ContextSpec::none()),
            warnings: Vec::new(),
            entity_map: None,
            continuation: SourceContinuation::Complete,
            partial_page: None,
        });
        let page = received_answer(&registration, outcome, document(expected));
        let outcome = ForwardReadOutcome {
            results: page.answer.into_iter().collect(),
            sources: MatchedSources::default(),
        };
        let mut answer = offline_service(Vec::new()).answered_states(outcome).await.results.pop().expect("one answer");
        settle(expected, &REQUESTED.parse::<Identifier>().expect("valid id"), &mut answer);
        answer
    }

    fn ids(answer: &ForwardedEntities) -> Vec<String> {
        answer.entities.iter().map(|received| received.state.id().to_string()).collect()
    }

    fn codes(answer: &ForwardedEntities) -> Vec<WarnCode> {
        answer.warnings.iter().map(NgsiLdWarning::code).collect()
    }

    fn vehicle(id: &str) -> sonic_rs::Value {
        json!({"id": id, "type": "Vehicle", "speed": {"type": "Property", "value": 1}})
    }

    #[test]
    fn only_a_flat_join_answers_side_by_side() {
        let id: Identifier = REQUESTED.parse().expect("valid id");
        let answer = |raw: &str| {
            let params = form::from_str::<GetEntityParams>(raw).expect("valid retrieve parameters");
            shape_of(ClientQuery::EntityRetrieve { id: &id, params: &params })
        };
        pretty_assertions::assert_eq!(answer("join=flat&joinLevel=1"), RetrievalShape::EntityBesideLinked);
        pretty_assertions::assert_eq!(answer("join=inline&joinLevel=1"), RetrievalShape::Entity);
        pretty_assertions::assert_eq!(answer("join=@none"), RetrievalShape::Entity);
        pretty_assertions::assert_eq!(answer(""), RetrievalShape::Entity);
    }

    #[tokio::test]
    async fn the_requested_entity_is_kept_without_a_warning() {
        let answer = settled(&vehicle(REQUESTED), RetrievalShape::Entity).await;
        pretty_assertions::assert_eq!(ids(&answer), vec![REQUESTED.to_owned()]);
        assert!(answer.warnings.is_empty(), "{:?}", answer.warnings);
    }

    /// Clause 5.7.1.4 merges what the sources return for the requested entity; another entity is a payload that cannot be used (clause 6.3.17, 111), and the identifier it names is the source's data, which is logged and not reported.
    #[tokio::test]
    async fn another_entity_is_dropped_with_a_warning_naming_the_source() {
        let answer = settled(&vehicle("urn:ngsi-ld:Vehicle:B"), RetrievalShape::Entity).await;
        assert!(answer.entities.is_empty(), "{:?}", ids(&answer));
        pretty_assertions::assert_eq!(codes(&answer), vec![WarnCode::RevalidationFailed]);
        let text = answer.warnings[0].to_string();
        assert!(text.contains("urn:ngsi-ld:ContextSourceRegistration:1") && text.contains(REQUESTED), "{text}");
        assert!(
            !text.contains("urn:ngsi-ld:Vehicle:B"),
            "a warning does not repeat what the source sent: {text}"
        );
    }

    /// A retrieval answers one Entity (clause 5.7.1), so an array is unusable even when it holds the requested entity.
    #[tokio::test]
    async fn an_array_is_dropped_with_a_warning_naming_the_source() {
        let answer = settled(&json!([vehicle(REQUESTED), vehicle("urn:ngsi-ld:Vehicle:B")]), RetrievalShape::Entity).await;
        assert!(answer.entities.is_empty(), "{:?}", ids(&answer));
        pretty_assertions::assert_eq!(codes(&answer), vec![WarnCode::RevalidationFailed]);
        assert!(
            answer.warnings[0].to_string().contains("urn:ngsi-ld:ContextSourceRegistration:1"),
            "{}",
            answer.warnings[0]
        );
    }

    /// Clause 4.5.23: the Linked Entities of a flat join stand beside the entity, and are attached to it rather than merged into it.
    #[tokio::test]
    async fn a_flat_join_attaches_the_linked_entities_to_the_requested_one() {
        let answer = settled(
            &json!([vehicle("urn:ngsi-ld:Vehicle:B"), vehicle(REQUESTED)]),
            RetrievalShape::EntityBesideLinked,
        )
        .await;
        pretty_assertions::assert_eq!(ids(&answer), vec![REQUESTED.to_owned()]);
        let linked: Vec<String> = answer.entities[0].linked.iter().map(|received| received.state.id().to_string()).collect();
        pretty_assertions::assert_eq!(linked, vec!["urn:ngsi-ld:Vehicle:B".to_owned()]);
        assert!(answer.warnings.is_empty(), "{:?}", answer.warnings);
    }

    #[tokio::test]
    async fn a_flat_join_without_the_requested_entity_is_dropped_with_a_warning() {
        let answer = settled(&json!([vehicle("urn:ngsi-ld:Vehicle:B")]), RetrievalShape::EntityBesideLinked).await;
        assert!(answer.entities.is_empty(), "{:?}", ids(&answer));
        pretty_assertions::assert_eq!(codes(&answer), vec![WarnCode::RevalidationFailed]);
    }

    #[tokio::test]
    async fn a_flat_join_answered_with_the_entity_alone_keeps_it() {
        let answer = settled(&vehicle(REQUESTED), RetrievalShape::EntityBesideLinked).await;
        pretty_assertions::assert_eq!(ids(&answer), vec![REQUESTED.to_owned()]);
        assert!(answer.warnings.is_empty(), "{:?}", answer.warnings);
    }

    /// The history of the entity `id`, without an attribute.
    fn history(id: &str) -> TemporalHistory {
        let entity = EntityDocument::new(Some(id.parse().expect("valid id")), Vec::new(), None, None, IndexMap::new());
        TemporalHistory::Instances(TemporalDocument::new(entity, EntitySystemTimes::default(), IndexMap::new()))
    }

    /// Clause 5.7.3.4 merges "remote Attribute data for the Entity". A source continuing a walk over Linked Entities answers with them too, and one asked a query with whatever it selects.
    #[test]
    fn a_temporal_retrieval_keeps_the_requested_history_alone() {
        let requested: Identifier = REQUESTED.parse().expect("valid id");
        let params = TemporalQueryParameters::default();
        let retrieval = |traversal| ClientQuery::TemporalRetrieve {
            id: &requested,
            params: &params,
            traversal,
        };
        for (query, kept, warned) in [
            (retrieval(TemporalTraversal::WalkedHere), vec![REQUESTED], vec![WarnCode::RevalidationFailed]),
            (retrieval(TemporalTraversal::Continued), vec!["urn:ngsi-ld:Vehicle:B", REQUESTED], vec![]),
            (ClientQuery::TemporalQuery(&params), vec!["urn:ngsi-ld:Vehicle:B", REQUESTED], vec![]),
        ] {
            let mut outcome = ForwardReadOutcome {
                results: vec![ForwardedTemporalEntities {
                    registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("valid id")),
                    mode: ForwardingMode::Inclusive,
                    entities: vec![history("urn:ngsi-ld:Vehicle:B"), history(REQUESTED)],
                    warnings: Vec::new(),
                    linked_map: None,
                    partial_pages: Vec::new(),
                }],
                sources: MatchedSources::default(),
            };
            settle_histories(query, &mut outcome);
            let answer = outcome.results.pop().expect("one answer");
            let ids: Vec<&str> = answer.entities.iter().filter_map(TemporalHistory::id).map(Identifier::as_str).collect();
            pretty_assertions::assert_eq!(ids, kept);
            pretty_assertions::assert_eq!(answer.warnings.iter().map(NgsiLdWarning::code).collect::<Vec<_>>(), warned);
        }
    }

    /// Clause 6.3.10 has a partial answer say how far it reaches into what was asked
    /// for. One without the requested entity reaches nowhere in its history, and an
    /// empty one is the source's word that it holds nothing up to there.
    #[test]
    fn where_another_history_stops_bounds_nothing_of_the_requested_one() {
        let requested: Identifier = REQUESTED.parse().expect("valid id");
        let params = TemporalQueryParameters::default();
        let query = ClientQuery::TemporalRetrieve {
            id: &requested,
            params: &params,
            traversal: TemporalTraversal::WalkedHere,
        };
        for (answered, stops) in [
            (vec!["urn:ngsi-ld:Vehicle:B"], false),
            (vec!["urn:ngsi-ld:Vehicle:B", REQUESTED], true),
            (vec![REQUESTED], true),
            (Vec::new(), true),
        ] {
            let range = "DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*".parse().expect("a content range");
            let mut outcome = ForwardReadOutcome {
                results: vec![ForwardedTemporalEntities {
                    registration_id: Some("urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("valid id")),
                    mode: ForwardingMode::Inclusive,
                    entities: answered.iter().copied().map(history).collect(),
                    warnings: Vec::new(),
                    linked_map: None,
                    partial_pages: vec![PartialPage::Ranged(range)],
                }],
                sources: MatchedSources::default(),
            };
            settle_histories(query, &mut outcome);
            pretty_assertions::assert_eq!(outcome.results[0].says_where_it_stops(), stops, "{answered:?}");
        }
    }

    #[test]
    fn a_retrieval_reads_one_object_and_a_flat_join_either_shape() {
        pretty_assertions::assert_eq!(document(RetrievalShape::Entity), AnswerDocument::Entity);
        pretty_assertions::assert_eq!(document(RetrievalShape::EntityBesideLinked), AnswerDocument::Entities);
    }
}
