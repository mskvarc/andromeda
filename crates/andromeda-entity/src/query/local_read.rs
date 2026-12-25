//! The query a read of the entities this broker holds runs (clause 5.7.2.4).
//!
//! Under split entities the local query of clause 5.7.2.4 matches the
//! identifier, id pattern and type alone and reads each local part whole: the
//! filters and the Attribute list decide on the aggregated Entities. Each read
//! states which of the two queries it runs.

use crate::query::source_held_hops::SourceHeldHops;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    filter::language_targeting::LanguageTargeting,
    projection::instance_system_times::InstanceSystemTimes,
};
use andromeda_ngsi_ld_representation::linked_resolution_failure::LinkedResolutionFailure;
use andromeda_ngsi_ld_request::query::entity::admitted::AdmittedEntityQuery;

/// The query one local read of an entity query runs.
#[derive(Debug, Clone, Copy)]
pub struct LocalRead<'q> {
    /// The query, as admitted.
    pub query: &'q AdmittedEntityQuery,
    /// The JSON-LD context the query's terms expand under.
    pub context: &'q ContextSpec,
    /// What the query's target languages could be and how they select
    /// languageMap keys.
    pub language_targeting: LanguageTargeting,
    /// Whether the read holds the entities to the filters split entities leave
    /// to the aggregated Entity.
    pub filters: CandidateFilters,
    /// Whether the Attribute instances read carry their clause 4.8 system
    /// times.
    pub instance_times: InstanceSystemTimes,
    /// The datasets a member the projection keeps an entity by is looked for
    /// in.
    pub member_datasets: MemberDatasets,
    /// What the hops of the query's `q` reach at context sources, further parts
    /// of the entities stored here included where Entities are split, `None`
    /// when they were not asked.
    pub reached: Option<&'q SourceHeldHops>,
}

impl LocalRead<'_> {
    /// This read as it lists the entities an Entity Map is created with.
    ///
    /// Clause 4.3.6.7 has the pages of a map apply the filters again, and a hop
    /// of `q` a source left unanswered decides on nothing: the entities naming
    /// what it holds would be left out of the map for good. The map then lists
    /// the candidates, as it does under split entities, and its pages decide.
    #[must_use]
    pub fn creating_a_map(self) -> Self {
        let unanswered = self
            .reached
            .is_some_and(|hops| hops.failures().iter().any(LinkedResolutionFailure::leaves_unanswered));
        LocalRead {
            filters: if unanswered { CandidateFilters::Deferred } else { self.filters },
            ..self
        }
    }
}

/// The datasets one of whose instances an Attribute needs for the projection of
/// a query to keep the entity holding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberDatasets {
    /// Those the query names, all of them where it names none.
    Named,
    /// Every dataset. Clause 4.3.6.2 has an auxiliary source's Attribute added
    /// only where nobody else has it, in whichever dataset, so an entity one is
    /// added to is read for it, and the merged entity is held to the named
    /// ones.
    Every,
}
