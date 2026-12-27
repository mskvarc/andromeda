//! A discovery request sent with `local=false` asks a source registered with `localOnly` for a local scope.

use andromeda_test_suite::{broker, context_source::ContextSource, forwarded_query::query_values, namespace::Namespace, source_discovery::entity_type_list};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    model::{Uri, discovery::EntityTypeList},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationManagementInfo},
};

/// Pins: Retrieve Available Entity Types sent with local false, over a registration whose management `localOnly` is true,
/// is forwarded once, with local true alone, and lists the type the source answers
/// Clause: 5.7.5, 5.5.13, 5.2.34, 6.3.18
/// Tenant: private (a type or attribute discovery request is forwarded to every source of the tenant supporting the
/// operation, clause 5.7.11, so every other file's registration would see it)
/// Recorded: clause 5.7.11 makes forwarding a discovery request optional; Andromeda forwards it
#[gtest]
#[tokio::test]
async fn o_fed_dsc_7404_discovery_with_local_false_asks_a_local_only_source_for_a_local_scope() -> Result<()> {
    let namespace = Namespace::fresh();
    let tenant = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let aircraft_type = namespace.entity_type("Aircraft")?;
    let held_there = EntityTypeList::builder()
        .id("urn:ngsi-ld:EntityTypeList:1".parse::<Uri>()?)
        .type_list([aircraft_type.clone()])
        .build();
    source.answer(Method::GET, "/a/ngsi-ld/v1/types", entity_type_list(&held_there)).await?;
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type)]).build()?])
        .operations([DistributedOperation::RetrieveEntityTypes])
        .management(RegistrationManagementInfo::builder().locality(Locality::Local).build()?)
        .build()?;
    tenant.registrations().register(&registration).send().await?;
    let types = tenant
        .with_accept(Accept::any())
        .entity_types()
        .list()
        .locality(Locality::Distributed)
        .send()
        .await?;
    expect_that!(types.type_list, contains(eq(&aircraft_type)));
    let scopes: Vec<_> = source
        .journal()
        .await?
        .iter()
        .filter(|request| request.url.path() == "/a/ngsi-ld/v1/types")
        .map(|request| query_values(request, "local"))
        .collect();
    expect_that!(scopes, elements_are![elements_are![eq("true")]]);
    Ok(())
}
