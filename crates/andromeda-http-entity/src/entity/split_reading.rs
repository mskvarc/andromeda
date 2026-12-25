//! What `splitEntities` leaves an entity query's local read, its merge and its
//! Entity Map to decide (clause 5.7.2.4).
//!
//! Under split entities the local query matches the identifier, id pattern
//! and type alone, and `q`, the geoquery, `scopeQ` and the Attribute list are
//! applied to the aggregated Entities, which only then are reduced by the
//! request's list (clause 5.7.2.5). While no Context Source answered an
//! entity, the local entities are the aggregated ones, so the store decides
//! them where it cuts the page and counts the collection, and no clause
//! 4.5.5.3 merge orders their instances by `modifiedAt`. The entities a hop of
//! `q` links them to may be split all the same, so the store is told what the
//! sources hold of those before it reads.

use crate::entity::{EntityResultExt, ProblemResponse, query_forwarding::ForwardedQueryResults};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::query::{
    EntityQueryService,
    answer_list::AnswerList,
    deferred_filters::GatheredAnswer,
    local_read::{LocalRead, MemberDatasets},
};
use andromeda_entity_map::recording::MapListing;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_linked_retrieval::holding::LinkedHolding;
use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    dataset_selector::DatasetSelector,
    filter::language_targeting::LanguageTargeting,
    projection::instance_system_times::InstanceSystemTimes,
    source_merge::SourceMerge,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_ngsi_ld_request::{deferred_split_filters::DeferredSplitFilters, query::entity::admitted::AdmittedEntityQuery, query_narrowing::ExecutionScope};
use axum::http::Uri as HttpUri;

/// Whether an entity query runs under `splitEntities`, and the filters it
/// holds back to the merged entities.
pub(crate) struct SplitReading {
    /// Whether the query is limited to this broker (clause 5.5.13).
    scope: ExecutionScope,
    /// What the local candidates of the query are held to: deferred under
    /// `splitEntities`, which the Entity Map the query mints lists them by.
    candidates: CandidateFilters,
    /// The filters held back from the local read once a source answered an
    /// entity, `None` while the local read decides every filter.
    deferred: Option<DeferredSplitFilters>,
    /// Whether what the sources answered with is merged into the local
    /// entities.
    merge: SourceMerge,
    /// The datasets the projection's members are looked for in: every one once
    /// an auxiliary source answered an entity (clause 4.3.6.2).
    member_datasets: MemberDatasets,
}

/// The reads an Entity Map lists the entities this broker holds by.
#[derive(Clone, Copy)]
pub(crate) struct MapReads<'q> {
    /// What a map the query mints is filled by.
    minted: LocalRead<'q>,
    /// What a map the query reuses is rechecked by.
    rechecked: LocalRead<'q>,
}

impl<'q> MapReads<'q> {
    /// The read a listing for the purpose `listing` runs.
    pub(crate) const fn listing(&self, listing: MapListing) -> LocalRead<'q> {
        match listing {
            MapListing::Minted => self.minted,
            MapListing::Rechecked => self.rechecked,
        }
    }
}

impl SplitReading {
    /// What `splitEntities`, in force when `split` says, leaves `query` to
    /// decide once the sources answered with `forwarded`; the held-back
    /// filters are taken out of `query`.
    pub(crate) fn of(query: &mut AdmittedEntityQuery, split: CandidateFilters, forwarded: Option<&ForwardedQueryResults>) -> SplitReading {
        let merge = forwarded.map_or(SourceMerge::Unmerged, ForwardedQueryResults::source_merge);
        let gathered = split == CandidateFilters::Deferred && merge == SourceMerge::Merged;
        SplitReading {
            scope: query.execution_scope(),
            candidates: split,
            deferred: gathered.then(|| query.defer_split_filters()),
            merge,
            member_datasets: if forwarded.is_some_and(ForwardedQueryResults::adds_auxiliary_entities) {
                MemberDatasets::Every
            } else {
                MemberDatasets::Named
            },
        }
    }

    /// Whether the query runs under `splitEntities`.
    pub(crate) fn is_split(&self) -> bool {
        self.candidates == CandidateFilters::Deferred
    }

    /// Who holds the Linked Entities of the query's join.
    pub(crate) const fn linked_holding(&self) -> LinkedHolding {
        match self.scope {
            ExecutionScope::Local => LinkedHolding::Local,
            ExecutionScope::Distributed => match self.candidates {
                CandidateFilters::Deferred => LinkedHolding::Split,
                CandidateFilters::Applied => LinkedHolding::Whole,
            },
        }
    }

    /// The local page read of `query`, its terms expanded under `context`
    /// and its target languages selecting keys under `language_targeting`.
    /// Its Attribute instances are read with their own system times when the
    /// response writes them as `sys_attrs` says (clause 6.3.11), or when a
    /// source's answer is merged into them (clause 4.5.5.3).
    pub(crate) const fn page_read<'q>(
        &self,
        query: &'q AdmittedEntityQuery,
        context: &'q ContextSpec,
        language_targeting: LanguageTargeting,
        sys_attrs: SysAttrsInclusion,
    ) -> LocalRead<'q> {
        LocalRead {
            query,
            context,
            language_targeting,
            filters: match self.deferred {
                Some(_) => CandidateFilters::Deferred,
                None => CandidateFilters::Applied,
            },
            instance_times: InstanceSystemTimes::of(sys_attrs, self.merge),
            member_datasets: self.member_datasets,
            reached: None,
        }
    }

    /// The reads the Entity Map of the query lists the local entities of
    /// `page_read` by, in the datasets the query names.
    ///
    /// A map the query mints takes every local candidate under `splitEntities`,
    /// as each source contributes every entity it answered with (clauses 5.7.2.4
    /// and 5.14.4.4), and otherwise those the query matches, or the candidates
    /// where a source left a hop of its `q` unanswered. One it reuses is
    /// rechecked as the page was decided, by the same filters and the same
    /// entities the hops of `q` reach, so what it keeps is what its pages answer
    /// (clause 5.5.9.3).
    pub(crate) fn map_reads<'q>(&self, page_read: LocalRead<'q>) -> MapReads<'q> {
        let rechecked = LocalRead {
            member_datasets: MemberDatasets::Named,
            ..page_read
        };
        MapReads {
            minted: LocalRead {
                filters: self.candidates,
                ..rechecked
            }
            .creating_a_map(),
            rechecked,
        }
    }

    /// The list the merge reduces the entities by, `named` being the
    /// `datasetId`s of the query: none while the held-back filters have still
    /// to decide on the whole merged entities, and otherwise the one each
    /// holder has selected its entities by.
    pub(crate) const fn merge_list<'q>(&self, list: AnswerList<'q>, named: &[DatasetSelector]) -> AnswerList<'q> {
        match self.deferred {
            Some(_) => AnswerList::UNRESTRICTED,
            None => list.selected_at_holders(named),
        }
    }

    /// The merged `entities` the query answers: those the held-back filters
    /// admit, reduced to `list`, or `entities` as merged when nothing was held
    /// back. The filters are read as `local` reads the query.
    ///
    /// # Errors
    ///
    /// The classified failure of compiling the held-back filters, or of
    /// reading the entities a hop of `q` links to.
    pub(crate) async fn answered(
        self,
        service: &EntityQueryService,
        target: &ContextTarget,
        entities: Vec<ReceivedState>,
        list: AnswerList<'_>,
        local: LocalRead<'_>,
        instance: &HttpUri,
    ) -> Result<GatheredAnswer<ReceivedState>, ProblemResponse> {
        match self.deferred {
            Some(deferred) => service
                .answer_gathered(target, entities, &deferred, list, local.context, local.language_targeting)
                .await
                .with_entity_instance(instance),
            None => Ok(GatheredAnswer { entities, reached: None }),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::{query_forwarding::ForwardedQueryResults, split_reading::SplitReading};
    use andromeda_entity::query::{
        answer_list::AnswerList,
        local_read::{LocalRead, MemberDatasets},
        source_held_hops::SourceHeldHops,
    };
    use andromeda_entity_map::recording::MapListing;
    use andromeda_federation::{
        outcome::ForwardedEntities,
        result_budget::{ResultBudget, ResultLimits},
    };
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_linked_retrieval::holding::LinkedHolding;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_expansion::received_state::ReceivedState;
    use andromeda_ngsi_ld_model::{entity_system_times::EntitySystemTimes, query::body::Query, registration::forwarding_mode::ForwardingMode};
    use andromeda_ngsi_ld_query::{
        candidate_filters::CandidateFilters,
        dataset_selector::{DatasetFilter, DatasetSelector},
        filter::{compilation::FilterAdmission, complexity::FilterComplexityLimits, language_targeting::LanguageTargeting},
        projection::{expanded_projection::ExpandedProjection, instance_system_times::InstanceSystemTimes, projected_members::ProjectedMembers},
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use andromeda_ngsi_ld_request::query::entity::{admitted::AdmittedEntityQuery, operation::EntityQueryOperation, parameters::EntityQueryParameters};
    use iri_rs::IriBuf;
    use sonic_rs::{Value, json};
    use std::{num::NonZeroU32, ptr, sync::Arc};

    /// A query filtering by `q`, admitted for Query Entities.
    fn filtered() -> AdmittedEntityQuery {
        admitted(&json!({"type": "Query", "q": "speed>50"}), None)
    }

    /// The query of the clause 5.2.23 `body` sent with `local`, admitted for Query
    /// Entities.
    fn admitted(body: &Value, local: Option<bool>) -> AdmittedEntityQuery {
        let body: Query = sonic_rs::from_value(body).expect("a valid clause 5.2.23 body");
        let admission = FilterAdmission {
            complexity: FilterComplexityLimits::PARSED,
            language_targeting: LanguageTargeting::Specification,
        };
        let mut parameters = EntityQueryParameters::try_from(body).expect("an entity-applicable query");
        parameters.local = local;
        parameters.admit(EntityQueryOperation::Query, admission).expect("a query validation admits")
    }

    /// What the sources answered with: `entities` from one inclusive source.
    fn forwarded(entities: Vec<ReceivedState>) -> ForwardedQueryResults {
        let limit = NonZeroU32::new(100).expect("a positive limit");
        ForwardedQueryResults {
            primary: vec![ForwardedEntities {
                registration_id: None,
                mode: ForwardingMode::Inclusive,
                information: Arc::default(),
                entities,
                warnings: Vec::new(),
                linked_map: None,
            }],
            auxiliary: Vec::new(),
            warnings: Vec::new(),
            contributions: Vec::new(),
            budget: ResultBudget::new(ResultLimits {
                distinct_entities: limit,
                source_rows: limit,
            }),
        }
    }

    fn vehicle() -> ReceivedState {
        let document = json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.com/Vehicle"]}]);
        ReceivedState {
            state: EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state"),
            system_times: EntitySystemTimes::default(),
            linked: Vec::new(),
        }
    }

    /// Clause 5.7.2.4: once a source answered an entity, the local read takes
    /// each part whole and the filters wait for the merged entities.
    #[test]
    fn a_split_query_a_source_answered_defers_its_filters_to_the_merged_entities() {
        let mut query = filtered();
        let reading = SplitReading::of(&mut query, CandidateFilters::Deferred, Some(&forwarded(vec![vehicle()])));
        let context = ContextSpec::core_only();

        assert!(query.q.is_none(), "q waits for the merged entities");
        pretty_assertions::assert_eq!(
            reading
                .page_read(&query, &context, LanguageTargeting::Specification, SysAttrsInclusion::Strip)
                .filters,
            CandidateFilters::Deferred
        );
    }

    /// While no source answered an entity the local entities are the merged
    /// ones, so the local read decides every filter. The minted map still
    /// lists every local candidate, and a reused one is rechecked by the filters
    /// and the entities at the sources the page was read by (clause 5.5.9.3).
    #[test]
    fn a_split_query_no_source_answered_is_decided_by_the_local_read() {
        let mut query = filtered();
        let reading = SplitReading::of(&mut query, CandidateFilters::Deferred, Some(&forwarded(Vec::new())));
        let context = ContextSpec::core_only();
        let hops = SourceHeldHops::default();
        let page_read = LocalRead {
            reached: Some(&hops),
            ..reading.page_read(&query, &context, LanguageTargeting::Specification, SysAttrsInclusion::Strip)
        };
        let map_reads = reading.map_reads(page_read);

        assert!(query.q.is_some(), "the local read decides q");
        pretty_assertions::assert_eq!(page_read.filters, CandidateFilters::Applied);
        pretty_assertions::assert_eq!(map_reads.listing(MapListing::Minted).filters, CandidateFilters::Deferred);
        let rechecked = map_reads.listing(MapListing::Rechecked);
        pretty_assertions::assert_eq!(rechecked.filters, CandidateFilters::Applied);
        assert!(
            rechecked.reached.is_some_and(|reached| ptr::eq(reached, &raw const hops)),
            "the hops of q reach what the page's reached"
        );
    }

    /// Clause 5.5.13 with Table 5.2.33-1: `local`, and the `*` type that implies it,
    /// leave this broker as the one holder of what the query joins.
    #[test]
    fn the_join_of_a_query_limited_to_this_broker_has_no_other_holder() {
        for (entity_type, local, split, holding) in [
            ("Vehicle", Some(true), CandidateFilters::Applied, LinkedHolding::Local),
            ("*", None, CandidateFilters::Applied, LinkedHolding::Local),
            ("Vehicle", None, CandidateFilters::Applied, LinkedHolding::Whole),
            ("Vehicle", Some(false), CandidateFilters::Deferred, LinkedHolding::Split),
        ] {
            let mut query = admitted(&json!({"type": "Query", "entities": [{"type": entity_type}]}), local);
            let reading = SplitReading::of(&mut query, split, None);
            pretty_assertions::assert_eq!(reading.linked_holding(), holding, "type {entity_type}, local {local:?}");
        }
    }

    /// Without split entities every holder decides the filters, the local
    /// read and the map listing alike.
    #[test]
    fn an_unsplit_query_holds_every_read_to_its_filters() {
        let mut query = filtered();
        let reading = SplitReading::of(&mut query, CandidateFilters::Applied, Some(&forwarded(vec![vehicle()])));
        let context = ContextSpec::core_only();
        let page_read = reading.page_read(&query, &context, LanguageTargeting::Specification, SysAttrsInclusion::Strip);

        assert!(query.q.is_some());
        assert!(!reading.is_split());
        pretty_assertions::assert_eq!(page_read.filters, CandidateFilters::Applied);
        let map_reads = reading.map_reads(page_read);
        for listing in [MapListing::Minted, MapListing::Rechecked] {
            pretty_assertions::assert_eq!(map_reads.listing(listing).filters, CandidateFilters::Applied, "{listing:?}");
        }
    }

    /// Clause 5.7.2.4: "it shall contain at least one of the Attributes in the
    /// projection Attribute list" is read over every dataset, and a source told
    /// the list and the `datasetId`s has read it before it left out the
    /// instances of the others. A bare entity is then one it selected, and
    /// without a `datasetId` one that holds no listed Attribute.
    #[test]
    fn a_bare_entity_of_a_source_is_answered_under_attrs_beside_a_dataset() {
        let speed = [IriBuf::new("https://example.com/speed".to_owned()).expect("a valid IRI")];
        let projection = ExpandedProjection::default();
        let list = AnswerList::new(&projection, &speed, &ProjectedMembers::Unconditional, &DatasetFilter::Unfiltered);
        let mut query = filtered();
        let reading = SplitReading::of(&mut query, CandidateFilters::Applied, Some(&forwarded(vec![vehicle()])));
        let named: [DatasetSelector; 1] = ["urn:ngsi-ld:Dataset:a".parse().expect("a valid dataset selector")];
        for (named, answered) in [(named.as_slice(), 1), (&[], 0)] {
            let merged = forwarded(vec![vehicle()])
                .merge_onto(Vec::new(), reading.merge_list(list, named))
                .expect("a merge within its budget");
            pretty_assertions::assert_eq!(merged.entities.len(), answered, "{named:?}");
        }
    }

    /// Clause 4.3.6.2: an auxiliary Attribute is added only where nobody else
    /// has it in any dataset, so once a source answered one the entities held
    /// here are read over every dataset. The map lists what the query matches,
    /// which is read over the named ones.
    #[test]
    fn the_part_an_auxiliary_source_is_added_to_is_read_over_every_dataset() {
        let auxiliary = |entities: Vec<ReceivedState>| ForwardedQueryResults {
            auxiliary: vec![ForwardedEntities {
                registration_id: None,
                mode: ForwardingMode::Auxiliary,
                information: Arc::default(),
                entities,
                warnings: Vec::new(),
                linked_map: None,
            }],
            ..forwarded(Vec::new())
        };
        let context = ContextSpec::core_only();
        for (answers, read_over) in [
            (auxiliary(vec![vehicle()]), MemberDatasets::Every),
            (auxiliary(Vec::new()), MemberDatasets::Named),
            (forwarded(vec![vehicle()]), MemberDatasets::Named),
        ] {
            let mut query = filtered();
            let reading = SplitReading::of(&mut query, CandidateFilters::Applied, Some(&answers));
            let page_read = reading.page_read(&query, &context, LanguageTargeting::Specification, SysAttrsInclusion::Strip);
            pretty_assertions::assert_eq!(page_read.member_datasets, read_over);
            let map_reads = reading.map_reads(page_read);
            for listing in [MapListing::Minted, MapListing::Rechecked] {
                pretty_assertions::assert_eq!(map_reads.listing(listing).member_datasets, MemberDatasets::Named, "{listing:?}");
            }
        }
    }

    /// How the local page read of a query takes its instances' own system
    /// times, when the response writes them as `sys_attrs` says and the
    /// sources answered with `forwarded`.
    fn instance_times(sys_attrs: SysAttrsInclusion, forwarded: Option<&ForwardedQueryResults>) -> InstanceSystemTimes {
        let mut query = filtered();
        let reading = SplitReading::of(&mut query, CandidateFilters::Applied, forwarded);
        let context = ContextSpec::core_only();
        reading.page_read(&query, &context, LanguageTargeting::Specification, sys_attrs).instance_times
    }

    /// Clause 6.3.11: a response without `sysAttrs` writes no instance's
    /// system times, and no source answer is merged into a local query.
    #[test]
    fn a_local_query_without_sys_attrs_reads_its_instances_without_system_times() {
        pretty_assertions::assert_eq!(instance_times(SysAttrsInclusion::Strip, None), InstanceSystemTimes::Unneeded);
    }

    #[test]
    fn a_query_no_source_answered_without_sys_attrs_reads_its_instances_without_system_times() {
        pretty_assertions::assert_eq!(
            instance_times(SysAttrsInclusion::Strip, Some(&forwarded(Vec::new()))),
            InstanceSystemTimes::Unneeded
        );
    }

    /// Clause 4.5.5.3: the merge with what a source answered orders the
    /// instances by `modifiedAt`, whether or not the response writes it.
    #[test]
    fn a_query_a_source_answered_reads_its_instances_with_system_times() {
        pretty_assertions::assert_eq!(
            instance_times(SysAttrsInclusion::Strip, Some(&forwarded(vec![vehicle()]))),
            InstanceSystemTimes::Needed
        );
    }

    #[test]
    fn a_query_with_sys_attrs_reads_its_instances_with_system_times() {
        pretty_assertions::assert_eq!(instance_times(SysAttrsInclusion::Include, None), InstanceSystemTimes::Needed);
    }
}
