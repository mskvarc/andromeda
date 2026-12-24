//! Answering a page of an entity query one Entity at a time.

use crate::{
    error::EntityError,
    port::{retrieved_entity::RetrievedEntity, stored_entry::StoredEntry},
    query::{
        EntityQueryService,
        entity_versions::VersionRead,
        local_read::{LocalRead, MemberDatasets},
        service_test_double::{admitted_query, service},
        streamed_page::{AnswerListing, EntityPageFailure, StreamedEntityQuery, StreamedEntityWriting},
    },
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_ngsi_ld_query::{
    candidate_filters::CandidateFilters,
    filter::language_targeting::LanguageTargeting,
    projection::instance_system_times::InstanceSystemTimes,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use futures::{StreamExt, stream};
use sonic_rs::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn vehicle_id(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

fn read_vehicle(number: u32) -> StoredEntry<RetrievedEntity> {
    let document = json!([{
        "@id": vehicle_id(number).as_str(),
        "@type": ["https://example.com/Vehicle"],
        "https://example.com/speed": [{"@type": ["https://uri.etsi.org/ngsi-ld/Property"], "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]}]
    }]);
    let state = EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored state");
    let instant = "2026-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
    StoredEntry::Read(RetrievedEntity {
        state: Arc::new(state),
        sys_attrs: SysAttrsSnapshot {
            created_at: instant,
            modified_at: instant,
            expires_at: None,
        },
    })
}

async fn opened(service: &EntityQueryService) -> StreamedEntityQuery {
    let query = admitted_query("type=Vehicle");
    let context = ContextSpec::core_only();
    service
        .open_streamed_query(LocalRead {
            query: &query,
            context: &context,
            language_targeting: LanguageTargeting::Specification,
            filters: CandidateFilters::Applied,
            instance_times: InstanceSystemTimes::Needed,
            member_datasets: MemberDatasets::Named,
            reached: None,
        })
        .await
        .expect("a compiled query")
}

fn writing(context: &ContextSpec) -> StreamedEntityWriting<'_> {
    StreamedEntityWriting {
        read: VersionRead {
            id_override: None,
            sys_attrs: SysAttrsInclusion::Strip,
            dataset_ids: &[],
        },
        context,
        names: None,
        listing: AnswerListing::AsStored,
    }
}

#[tokio::test]
async fn every_readable_entity_is_written_in_page_order_and_the_unreadable_ones_are_named() {
    let service = service();
    let query = opened(&service).await;
    let context = ContextSpec::core_only();
    let entries = stream::iter([read_vehicle(1), StoredEntry::Unreadable(vehicle_id(2)), read_vehicle(3)].map(Ok::<_, EntityError>));
    let mut written = Vec::new();
    let unreadable = service
        .write_streamed_page(query, entries, writing(&context), |entity| {
            written.push(entity.id.clone());
            Ok::<(), &str>(())
        })
        .await
        .expect("a written page");
    pretty_assertions::assert_eq!(written, vec![vehicle_id(1), vehicle_id(3)]);
    pretty_assertions::assert_eq!(unreadable, vec![vehicle_id(2)]);
}

/// The writer refuses the second Entity, as the page writer refuses the one
/// that passes the byte ceiling: the Entities after it are never pulled.
#[tokio::test]
async fn a_refused_entity_ends_the_page_before_the_entities_after_it_are_pulled() {
    let service = service();
    let query = opened(&service).await;
    let context = ContextSpec::core_only();
    let pulled = AtomicUsize::new(0);
    let entries = stream::iter((1..=5).map(read_vehicle).map(Ok::<_, EntityError>)).inspect(|_| {
        pulled.fetch_add(1, Ordering::Relaxed);
    });
    let mut written = 0;
    let outcome = service
        .write_streamed_page(query, entries, writing(&context), |_| {
            written += 1;
            if written == 2 { Err("the page passed its ceiling") } else { Ok(()) }
        })
        .await;
    assert!(matches!(outcome, Err(EntityPageFailure::Write("the page passed its ceiling"))));
    pretty_assertions::assert_eq!(pulled.load(Ordering::Relaxed), 2);
}
