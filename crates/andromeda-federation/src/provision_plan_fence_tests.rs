//! Clause 4.3.6.3: a distributed write records what the registrations stood
//! at before it read them, the fence its local part is committed under:
//! nothing on a Snapshot, which is never forwarded, that the tenant held none
//! where its census counts none, and the change clock's committed revision
//! otherwise.

use crate::{
    FederationService,
    fixed_registration_store::offline_service,
    operation::{ForwardingOperation, ProvisionResource},
    request::{ForwardProvisionRequest, TriggeringRequest},
    written_part::WrittenPart,
};
use andromeda_context_commit::registration_fence::RegistrationFence;
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{csource_change_revision::CsourceChangeRevision, registration::ContextSourceRegistration};
use sonic_rs::json;

const ENTITY_ID: &str = "urn:ngsi-ld:Vehicle:1";

/// An inclusive registration of an unrelated Building, which the tenant holds
/// but no write of the fixture Vehicle reaches.
fn building_registration() -> ContextSourceRegistration {
    sonic_rs::from_value(&json!({
        "id": "urn:ngsi-ld:csr:building",
        "type": "ContextSourceRegistration",
        "endpoint": "https://peer.example.org",
        "information": [{"entities": [{"type": "https://example.org/Building"}]}],
        "status": "ok",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    }))
    .expect("valid registration")
}

/// The fence `service` plans an Append Entity Attributes of the fixture
/// Vehicle on `target` under.
async fn planned_fence(service: &FederationService, target: &ContextTarget) -> RegistrationFence {
    let entity_id: Identifier = ENTITY_ID.parse().expect("valid identifier");
    let context = ContextSpec::none();
    let request = ForwardProvisionRequest {
        resource: ProvisionResource::Entities,
        entity_id: &entity_id,
        entity_type_selector: None,
        part: WrittenPart::Attributes,
        dataset: None,
        method: reqwest::Method::POST,
        context: &context,
        operation: ForwardingOperation::AppendEntityAttributes,
        query_string: None,
        triggering: TriggeringRequest { via: None, headers: None },
    };
    service.plan_provision(target, &request).await.expect("the plan is made").fence()
}

#[tokio::test]
async fn a_write_in_a_tenant_holding_no_registration_records_that_it_held_none() {
    pretty_assertions::assert_eq!(
        planned_fence(&offline_service(Vec::new()), &ContextTarget::Live).await,
        RegistrationFence::NoneHeld
    );
}

/// A registration the write does not reach still moves the revision when it
/// changes, so the fence is the revision whatever the write matched.
#[tokio::test]
async fn a_write_in_a_tenant_holding_registrations_records_the_committed_revision() {
    pretty_assertions::assert_eq!(
        planned_fence(&offline_service(vec![building_registration()]), &ContextTarget::Live).await,
        RegistrationFence::AtRevision(CsourceChangeRevision::from(1))
    );
}

#[tokio::test]
async fn a_write_on_a_snapshot_records_no_fence() {
    let key = SnapshotKey::try_from(3).expect("positive key");
    let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(key, "urn:ngsi-ld:Snapshot:abc".parse().expect("valid snapshot uri")));
    pretty_assertions::assert_eq!(
        planned_fence(&offline_service(vec![building_registration()]), &snapshot).await,
        RegistrationFence::Unfenced
    );
}
