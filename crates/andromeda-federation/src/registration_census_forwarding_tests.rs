//! A retrieval, a query and a single-entity write in a tenant holding no
//! registration read neither the registration store nor the local entity's
//! types, while the same requests in a tenant holding the registration that
//! covers them match it.

use crate::{
    FederationService,
    fixed_registration_store::{FixedRegistrationStore, settings},
    forwarded_query::client_query::ClientQuery,
    local_entity_type::LocalEntityTypeResolver,
    local_source::LocalSource,
    operation::{ForwardingOperation, ProvisionResource},
    request::{CsrModeFilter, EntityMapInUse, ForwardProvisionRequest, ForwardQueryRequest, ForwardRetrieveRequest, QueryDelivery, TriggeringRequest},
    result_budget::{ResultBudget, ResultLimits},
    source_reach::SourceReach,
    split_entities::SplitEntities,
    written_part::WrittenPart,
};
use andromeda_configuration::schema::federation::FederationConfig;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    context_source_alias::ContextSourceAlias,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::parameters::EntityQueryParameters};
use andromeda_registration::{registration_census::RegistrationCensus, store::registration_directory::RegistrationDirectory};
use andromeda_tenancy::{context_source_alias::ContextSourceAliases, tenant_ref::TenantRef};
use futures::future::BoxFuture;
use pct::form;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const ENTITY_ID: &str = "urn:ngsi-ld:Vehicle:1";

/// An exclusive registration of the fixture Vehicle advertising only the two
/// reads, so a write it covers is claimed by it without contacting it.
fn vehicle_registration() -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:ContextSourceRegistration:vehicle",
        "type": "ContextSourceRegistration",
        "endpoint": "https://peer.example.org",
        "mode": "exclusive",
        "information": [{"entities": [{"id": ENTITY_ID, "type": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}]}],
        "operations": ["retrieveEntity", "queryEntity"],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("a valid registration")
}

/// A local-type resolver holding no entity, counting how often it is asked.
#[derive(Default)]
struct CountedLocalTypes {
    /// How many lookups of a local entity's types ran.
    asked: AtomicUsize,
}

impl LocalEntityTypeResolver for CountedLocalTypes {
    fn local_entity_types<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _id: &'resolver Identifier,
    ) -> BoxFuture<'resolver, Vec<EntityTypeName>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Vec::new() })
    }

    fn types_of_entities<'resolver>(
        &'resolver self,
        _target: &'resolver ContextTarget,
        _ids: &'resolver [Identifier],
    ) -> BoxFuture<'resolver, HashMap<Identifier, Vec<EntityTypeName>>> {
        Box::pin(async { HashMap::new() })
    }
}

/// A store holding the fixture registration, the local-type resolver, and a
/// forwarding service over both whose census counts `census`.
struct Tenant {
    /// The registration store the service reads.
    store: Arc<FixedRegistrationStore>,
    /// The local-type resolver the service reads.
    local_types: Arc<CountedLocalTypes>,
    /// The forwarding service.
    service: FederationService,
}

impl Tenant {
    /// The tenant whose census counts the registrations its store holds.
    fn counted() -> Tenant {
        let store = Arc::new(FixedRegistrationStore::new(vec![vehicle_registration()]));
        let census = store.census();
        Tenant::with(store, census)
    }

    /// The tenant whose census counts no registration.
    fn holding_none() -> Tenant {
        Tenant::with(Arc::new(FixedRegistrationStore::new(vec![vehicle_registration()])), RegistrationCensus::new(0))
    }

    /// The tenant over `store`, its census counting `census`.
    fn with(store: Arc<FixedRegistrationStore>, census: RegistrationCensus) -> Tenant {
        let local_types = Arc::new(CountedLocalTypes::default());
        let shared_store: Arc<FixedRegistrationStore> = Arc::clone(&store);
        let shared_types: Arc<CountedLocalTypes> = Arc::clone(&local_types);
        let service = FederationService::new(
            Arc::clone(&shared_store) as Arc<dyn RegistrationDirectory>,
            shared_store,
            census,
            shared_types,
            JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds"),
            LocalSource::new(
                ContextSourceAliases::new(ContextSourceAlias::new("andromeda-test").expect("a valid alias")),
                TenantRef::UnnamedDefault,
            ),
            &settings(FederationConfig::default()),
        )
        .expect("the service builds");
        Tenant { store, local_types, service }
    }

    /// How many registration lookups and local-type lookups ran.
    fn reads(&self) -> (usize, usize) {
        (self.store.asked_specifications().len(), self.local_types.asked.load(Ordering::SeqCst))
    }

    /// How many registrations a retrieval of the fixture Vehicle matches.
    async fn retrieval_matches(&self) -> usize {
        let entity_id: Identifier = ENTITY_ID.parse().expect("a valid identifier");
        let params = GetEntityParams::default();
        let context = ContextSpec::none();
        let request = ForwardRetrieveRequest {
            entity_id: &entity_id,
            reach: SourceReach::Every,
            client_query: ClientQuery::EntityRetrieve {
                id: &entity_id,
                params: &params,
            },
            context: &context,
            triggering: TriggeringRequest::default(),
            mode_filter: CsrModeFilter::All,
            entity_map: EntityMapInUse::None,
        };
        self.service
            .match_retrieve(&ContextTarget::Live, &request)
            .await
            .expect("the registrations are matched")
            .into_registrations()
            .len()
    }

    /// How many registrations a query of Vehicles matches.
    async fn query_matches(&self) -> usize {
        let query: EntityQueryParameters = form::from_str("type=Vehicle").expect("a valid query");
        let context = ContextSpec::none();
        let budget = ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::new(100).expect("a positive limit"),
            source_rows: NonZeroU32::new(100).expect("a positive limit"),
        });
        let request = ForwardQueryRequest {
            client_query: ClientQuery::EntityQuery(&query),
            delivery: QueryDelivery::Query,
            split: SplitEntities::Complete,
            context: &context,
            triggering: TriggeringRequest::default(),
            csf: None,
            geo: None,
            entity_map: EntityMapInUse::None,
            budget: &budget,
        };
        self.service
            .match_query(&ContextTarget::Live, &request)
            .await
            .expect("the registrations are matched")
            .into_registrations()
            .len()
    }

    /// Whether a registration reads the payload of a Partial Attribute
    /// Update of the fixture Vehicle's speed, whose request names no type.
    async fn attribute_update_is_claimed(&self) -> bool {
        let entity_id: Identifier = ENTITY_ID.parse().expect("a valid identifier");
        let speed: AttributeName = "speed".parse().expect("a valid attribute name");
        let context = ContextSpec::none();
        let request = ForwardProvisionRequest {
            resource: ProvisionResource::Entities,
            entity_id: &entity_id,
            entity_type_selector: None,
            part: WrittenPart::Attribute(&speed),
            dataset: None,
            method: reqwest::Method::PATCH,
            context: &context,
            operation: ForwardingOperation::PartialUpdateAttribute,
            query_string: None,
            triggering: TriggeringRequest::default(),
        };
        self.service
            .plan_provision(&ContextTarget::Live, &request)
            .await
            .expect("the plan is made")
            .reads_payload()
    }
}

#[tokio::test]
async fn a_retrieval_reads_no_registration_in_a_tenant_holding_none() {
    let counted = Tenant::counted();
    assert_eq!(counted.retrieval_matches().await, 1);
    assert_eq!(counted.reads(), (1, 0));
    let holding_none = Tenant::holding_none();
    assert_eq!(holding_none.retrieval_matches().await, 0);
    assert_eq!(holding_none.reads(), (0, 0));
}

#[tokio::test]
async fn a_query_reads_no_registration_in_a_tenant_holding_none() {
    let counted = Tenant::counted();
    assert_eq!(counted.query_matches().await, 1);
    assert_eq!(counted.reads(), (1, 0));
    let holding_none = Tenant::holding_none();
    assert_eq!(holding_none.query_matches().await, 0);
    assert_eq!(holding_none.reads(), (0, 0));
}

/// The request names no type, so in a tenant holding registrations the local
/// entity's types are read to match it (clause 5.12).
#[tokio::test]
async fn a_single_entity_write_reads_no_registration_nor_local_type_in_a_tenant_holding_none() {
    let counted = Tenant::counted();
    assert!(counted.attribute_update_is_claimed().await);
    assert_eq!(counted.reads(), (1, 1));
    let holding_none = Tenant::holding_none();
    assert!(!holding_none.attribute_update_is_claimed().await);
    assert_eq!(holding_none.reads(), (0, 0));
}
