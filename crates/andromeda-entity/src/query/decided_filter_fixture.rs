//! Who decides a filter over split Entities, for the tests that hold both ways to one
//! answer: the store, told what the context sources hold, and the memory, over the
//! merged entities.

use crate::{
    error::EntityError,
    query::{
        answer_list::AnswerList,
        expanded_fixture::named,
        hop_tenant_test_double::{Tenant, received},
        linked_filter_states::standing,
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::split_entities::SplitEntities;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::{admission::LinkedOperation, filter_hops::FilterHops};
use andromeda_ngsi_ld_entity::queried::linked_states::LinkedStates;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    filter::{Filter, compilation::admit_q_filter, language_targeting::LanguageTargeting},
    name_stage::Written,
};
use andromeda_ngsi_ld_query_evaluation::q::filter_run::filter_holds;
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, error::ParameterError};
use chrono::Utc;
use std::{num::NonZeroU32, sync::Arc};

/// Who decides a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecidedBy {
    /// The store, by the filter it is told to run over the entities it holds.
    Store,
    /// The memory, over the merged entities.
    Memory,
}

impl DecidedBy {
    /// Both.
    pub(crate) const ALL: [DecidedBy; 2] = [DecidedBy::Store, DecidedBy::Memory];

    /// The identifiers of the Sensors `tenant` answers `query` with, the one on the
    /// filter `q`, in order.
    pub(crate) async fn answered(self, tenant: &Tenant, q: &str, query: &CompiledEntityQuery) -> Result<Vec<String>, EntityError> {
        let list = AnswerList::of(query);
        let sensors = tenant.store.entities.iter().filter(|entity| entity.id().as_str().starts_with("urn:s:"));
        let entities: Vec<ReceivedState> = match self {
            DecidedBy::Store => {
                let compiled = Arc::new(query.clone());
                let hops = tenant.service.source_held_hops(&ContextTarget::Live, &compiled, SplitEntities::Split).await?;
                let compiled = hops.applied_to(compiled);
                let now = Utc::now();
                let mut stored = LinkedStates::new();
                for held in tenant.store.entities.iter().filter(|held| !held.expired_at(now)) {
                    stored.insert(standing(Arc::new(held.clone()), now));
                }
                let q = compiled.selection.q.as_ref().expect("the query keeps its filter");
                let selected = sensors.filter(|entity| filter_holds(q.reading(), *entity, &stored));
                list.answered(selected.cloned().map(received).collect(), now)
            }
            DecidedBy::Memory => {
                let hops = FilterHops::new(LinkedOperation::QueryEntities, Some(JoinMode::Inline), NonZeroU32::new(4));
                let q = named(q).parse::<Filter<Written>>().expect("q parses");
                let deferred = DeferredSplitFilters {
                    q: Some(admit_q_filter::<ParameterError, _>(&q, tenant.service.filter_admission(), &hops).expect("the filter is admitted")),
                    ..DeferredSplitFilters::default()
                };
                let (sensors, context) = (sensors.cloned().map(received).collect(), ContextSpec::core_only());
                let service = &tenant.service;
                let answer = service.answer_gathered(&ContextTarget::Live, sensors, &deferred, list, &context, LanguageTargeting::Specification);
                answer.await?.entities
            }
        };
        let mut answered: Vec<String> = entities.iter().map(|entity| entity.state.id().to_string()).collect();
        answered.sort_unstable();
        Ok(answered)
    }
}
