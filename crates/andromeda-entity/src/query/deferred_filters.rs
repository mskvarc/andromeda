//! The filters `splitEntities` holds back from the forwarded query (clause
//! 5.7.2.4).
//!
//! With `splitEntities`, an entity's attributes may be spread across several
//! context sources, so no single source can decide whether the entity matches.
//! The attribute-reading filters (`q`, the geoquery, `scopeQ` and the
//! Attribute list) therefore stay with the broker: each source and the local
//! read answer whatever they hold, and the filters are applied here, once the
//! local and forwarded entities have been merged. Only then is each matching
//! entity reduced by the request's list (clause 5.7.2.5).
//!
//! The list decides on an entity before the filters do: one it leaves out is in no
//! answer whatever it links to, so nobody is asked for that, and what its
//! Relationships declare says nothing of the entities another one links to.

use crate::{
    error::EntityError,
    query::{EntityQueryService, answer_list::AnswerList, pending_step::chains_of, reached_entities::ReachedEntities},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{context_spec::ContextSpec, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_entity::{document::EntityDocument, entity_state::EntityState, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_query::{
    entity_filters::EntityFilters,
    filter::{
        Filter,
        compilation::{AdmittedFilter, FilterOptIns, compile_q_filter},
        compiled_filter::CompiledFilter,
        language_targeting::LanguageTargeting,
    },
    geo::compilation::compile_geo_query,
    name_stage::Expanded,
    term_expander::TermExpander,
};
use andromeda_ngsi_ld_query_evaluation::{entity_filters::entity_filters_admit, queried_entity::linked_entities::NoLinkedEntities};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_ngsi_ld_request::deferred_split_filters::DeferredSplitFilters;
use chrono::Utc;

/// The merged entities a split query answers.
#[derive(Debug)]
pub struct GatheredAnswer<T> {
    /// The entities, in the order they came.
    pub entities: Vec<T>,
    /// The linked Entities the hops of `q` were decided on, `None` where the
    /// filters follow none.
    pub reached: Option<ReachedEntities>,
}

impl<T> GatheredAnswer<T> {
    /// What the context sources asked for the entities a hop of `q` reaches
    /// left unanswered.
    #[must_use]
    pub fn failures(&self) -> &[LinkedResolutionFailure] {
        self.reached.as_ref().map_or(&[], ReachedEntities::failures)
    }
}

impl EntityQueryService {
    /// The merged `entities` of a split query that the query answers, in the
    /// order they come: each one that `list` leaves in the answer (the Attribute
    /// list, or a `pick` or `omit` it keeps a member under) and the `deferred`
    /// filters admit, both decided on the whole merged entity, then reduced to
    /// `list` (clauses 5.7.2.4 and 5.7.2.5).
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::Query`] when `q` or the geoquery cannot be
    /// compiled against `context`, and the store's [`EntityError`] when the
    /// entities a hop of `q` links to cannot be read.
    pub async fn answer_gathered<T: AsRef<EntityState> + AsMut<EntityState> + Send + Sync>(
        &self,
        target: &ContextTarget,
        mut entities: Vec<T>,
        deferred: &DeferredSplitFilters,
        list: AnswerList<'_>,
        context: &ContextSpec,
        language_targeting: LanguageTargeting,
    ) -> Result<GatheredAnswer<T>, EntityError> {
        let now = Utc::now();
        entities.retain(|entity| list.admits(entity.as_ref(), now));
        let mut answer = self.retain_matching(target, entities, deferred, context, language_targeting).await?;
        for entity in &mut answer.entities {
            list.reduce(entity.as_mut());
        }
        Ok(answer)
    }

    /// Keep the merged `entities` the `deferred` filters admit, in the order
    /// they come, each decided on the state it holds.
    ///
    /// Clause 5.7.2.4: with `splitEntities` no single source held enough of an
    /// entity to decide `q`, the geoquery or `scopeQ`, so those are evaluated
    /// once here, over the merged result. The merged entities are already in
    /// the model, so the filters, expanded under `context`, are evaluated over
    /// the document each one is. The entities a `rel{…}` hop of `q` crosses
    /// into (clause 4.9) are assembled as they are, from the part `target` holds
    /// now and those of the context sources (clause 4.3.6.7), and its target
    /// languages select keys under `language_targeting`, the level the request
    /// runs under.
    ///
    /// # Errors
    ///
    /// Returns [`EntityError::Query`] when `q` or the geoquery cannot be
    /// compiled against `context`, and the store's [`EntityError`] when the
    /// entities a hop of `q` links to cannot be read.
    async fn retain_matching<T: AsRef<EntityState> + Send + Sync>(
        &self,
        target: &ContextTarget,
        entities: Vec<T>,
        deferred: &DeferredSplitFilters,
        context: &ContextSpec,
        language_targeting: LanguageTargeting,
    ) -> Result<GatheredAnswer<T>, EntityError> {
        // One preparation serves the deferred `q` and the geoquery alike.
        let prepared_context = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared_context);
        let q = match &deferred.q {
            Some(admitted) => Some(CompiledFilter::new(
                compile_deferred_q(admitted, deferred, &expander).await?,
                language_targeting.matching(),
            )),
            None => None,
        };
        let geo = compile_geo_query(deferred.geo.as_ref(), &expander, self.geo_admission).await?;
        let filters = EntityFilters {
            q: q.as_ref(),
            geo: geo.as_ref(),
            scope: deferred.scope_q.as_ref(),
        };

        let documents: Vec<(T, EntityDocument)> = entities
            .into_iter()
            .map(|entity| {
                let document = EntityDocument::from(entity.as_ref());
                (entity, document)
            })
            .collect();
        let reached = self.reached_from(target, &documents, filters).await?;
        let unlinked = LinkedStates::new();
        let linked = reached.as_ref().map_or(&unlinked, ReachedEntities::linked);
        let entities = documents
            .into_iter()
            .filter(|(_, document)| entity_filters_admit(filters, document, linked))
            .map(|(entity, _)| entity)
            .collect();
        Ok(GatheredAnswer { entities, reached })
    }

    /// The entities the `rel{…}` hops of the `q` of `filters` cross into from
    /// the merged `documents`, `None` when it takes no hop.
    ///
    /// They are read from the documents the other filters leave: one that fails a
    /// conjunct without a hop, the geoquery or the scope query is in no answer,
    /// so what it links to is asked of nobody.
    async fn reached_from<T: Sync>(
        &self,
        target: &ContextTarget,
        documents: &[(T, EntityDocument)],
        filters: EntityFilters<'_>,
    ) -> Result<Option<ReachedEntities>, EntityError> {
        match filters.q.filter(|q| q.filter().contains_linked_hop()) {
            Some(q) => {
                let own = q.without_hops();
                let open = EntityFilters { q: own.as_ref(), ..filters };
                let roots: Vec<&EntityDocument> = documents
                    .iter()
                    .map(|(_, document)| document)
                    .filter(|document| entity_filters_admit(open, *document, NoLinkedEntities))
                    .collect();
                self.assembled_linked_states(target, &roots, chains_of(q.filter()), Utc::now()).await.map(Some)
            }
            None => Ok(None),
        }
    }
}

/// Compile the deferred `q`, expanded under the opt-ins `deferred` carries.
async fn compile_deferred_q(admitted: &AdmittedFilter, deferred: &DeferredSplitFilters, expander: &impl TermExpander) -> Result<Filter<Expanded>, EntityError> {
    // Clause 4.9 EXAMPLE 11: the deferred filter is expanded under
    // the same `jsonKeys` declaration the local query used, so one
    // request has one expansion of one filter.
    let opt_ins = FilterOptIns::expanded(deferred.json_keys.as_deref(), deferred.expand_values.as_deref(), expander).await?;
    Ok(compile_q_filter(admitted, &opt_ins, expander).await?)
}

#[cfg(test)]
mod tests {
    use crate::query::{answer_list::AnswerList, service_test_double::service};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_linked_retrieval::{admission::LinkedOperation, filter_hops::FilterHops};
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
    use andromeda_ngsi_ld_model::entity_system_times::EntitySystemTimes;
    use andromeda_ngsi_ld_query::{
        entity::compiled::CompiledEntityQuery,
        entity_selection::EntitySelection,
        filter::{
            Filter,
            compilation::{AdmittedFilter, admit_q_filter},
            language_targeting::LanguageTargeting,
        },
        name_stage::Written,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
        scope::scope_query::ScopeQuery,
    };
    use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
    use iri_rs::IriBuf;
    use sonic_rs::json;

    /// The filter `q` writes, admitted for Query Entities under no join.
    fn admitted(q: &str) -> AdmittedFilter {
        let hops = FilterHops::new(LinkedOperation::QueryEntities, None, None);
        admit_q_filter::<ParameterError, _>(&q.parse::<Filter<Written>>().expect("q parses"), service().filter_admission(), &hops)
            .expect("the filter is admitted")
    }

    /// A merged Vehicle `id` whose `speed` is `speed`, in the scope `/Madrid`.
    fn vehicle(id: &str, speed: u32) -> ReceivedState {
        let document = json!([{
            "@id": id,
            "@type": ["https://example.com/Vehicle"],
            "https://uri.etsi.org/ngsi-ld/scope": [{"@value": "/Madrid"}],
            "https://example.com/speed": [{
                "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
                "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": speed}]
            }]
        }]);
        ReceivedState {
            state: EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }
    }

    /// The merged entities `deferred` keeps of a fast and a slow Vehicle, by
    /// identifier.
    async fn kept_of_two_vehicles(deferred: DeferredSplitFilters) -> Vec<String> {
        service()
            .retain_matching(
                &ContextTarget::Live,
                vec![vehicle("urn:ngsi-ld:Vehicle:fast", 80), vehicle("urn:ngsi-ld:Vehicle:slow", 40)],
                &deferred,
                &ContextSpec::core_only(),
                LanguageTargeting::Specification,
            )
            .await
            .expect("the deferred filters compile")
            .entities
            .into_iter()
            .map(|version| version.state.id().as_str().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn the_deferred_filters_keep_the_merged_entities_they_admit() {
        let deferred = DeferredSplitFilters {
            q: Some(admitted("\"https://example.com/speed\">50")),
            scope_q: Some("/Madrid".parse::<ScopeQuery>().expect("scopeQ parses")),
            ..DeferredSplitFilters::default()
        };
        pretty_assertions::assert_eq!(kept_of_two_vehicles(deferred).await, ["urn:ngsi-ld:Vehicle:fast"]);
    }

    #[tokio::test]
    async fn a_scope_query_no_merged_entity_meets_keeps_none() {
        let deferred = DeferredSplitFilters {
            scope_q: Some("/Paris".parse::<ScopeQuery>().expect("scopeQ parses")),
            ..DeferredSplitFilters::default()
        };
        pretty_assertions::assert_eq!(kept_of_two_vehicles(deferred).await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn deferring_no_filter_keeps_every_merged_entity() {
        pretty_assertions::assert_eq!(
            kept_of_two_vehicles(DeferredSplitFilters::default()).await,
            ["urn:ngsi-ld:Vehicle:fast", "urn:ngsi-ld:Vehicle:slow"]
        );
    }

    /// The merged entities a query compiled to `compiled` answers of a fast
    /// and a slow Vehicle under the `deferred` filters.
    async fn answered_of_two_vehicles(deferred: DeferredSplitFilters, compiled: &CompiledEntityQuery) -> Vec<ReceivedState> {
        service()
            .answer_gathered(
                &ContextTarget::Live,
                vec![vehicle("urn:ngsi-ld:Vehicle:fast", 80), vehicle("urn:ngsi-ld:Vehicle:slow", 40)],
                &deferred,
                AnswerList::of(compiled),
                &ContextSpec::core_only(),
                LanguageTargeting::Specification,
            )
            .await
            .expect("the deferred filters compile")
            .entities
    }

    /// Clauses 5.7.2.4 and 5.7.2.5: the Scope query reads the merged entity
    /// before a `pick` leaving out `scope` reduces it.
    #[tokio::test]
    async fn a_scope_query_decides_before_a_pick_leaving_out_the_scope() {
        let speed = ExpandedProjectionTerm::Attribute {
            iri: IriBuf::new("https://example.com/speed".to_owned()).expect("a valid IRI"),
            linked: Vec::new(),
        };
        let projection = ExpandedProjection::builder().pick(vec![speed]).build();
        let compiled = CompiledEntityQuery::builder()
            .selection(EntitySelection::builder().projected_members(ProjectedMembers::of(&projection)).build())
            .projection(projection)
            .build();
        let deferred = DeferredSplitFilters {
            scope_q: Some("/Madrid".parse::<ScopeQuery>().expect("scopeQ parses")),
            ..DeferredSplitFilters::default()
        };

        let answered = answered_of_two_vehicles(deferred, &compiled).await;

        pretty_assertions::assert_eq!(answered.len(), 2);
        assert!(answered.iter().all(|version| version.state.scope().is_none()), "the pick leaves out the scope");
    }

    /// Clause 5.7.2.4: a merged entity meeting `q` but holding none of the
    /// Attributes the list names is no answer.
    #[tokio::test]
    async fn a_merged_entity_holding_none_of_the_attrs_is_no_answer() {
        let compiled = CompiledEntityQuery::builder()
            .selection(
                EntitySelection::builder()
                    .attrs(vec![IriBuf::new("https://example.com/brand".to_owned()).expect("a valid IRI")])
                    .build(),
            )
            .build();
        let deferred = DeferredSplitFilters {
            q: Some(admitted("\"https://example.com/speed\">50")),
            ..DeferredSplitFilters::default()
        };

        pretty_assertions::assert_eq!(answered_of_two_vehicles(deferred, &compiled).await, Vec::<ReceivedState>::new());
    }
}
