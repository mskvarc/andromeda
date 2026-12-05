//! A query member written under a term redefining its core term is read as its expansion.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    core_context::core_entry,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    unchecked_outcome::read_as,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        ContextDelivery,
        UncheckedDocument,
        operation::{QueryEntities, QueryMethod},
    },
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext, Lossless, RawJson},
    query::builders::SelectorTypeBuilder,
};
use std::str;

/// The broker, writing its bodies as application/ld+json under the inline @context `definition` and the Core
/// @context.
fn under(broker: &BrokerClient, definition: &str) -> Result<BrokerClient> {
    Ok(broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(definition.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody))
}

/// Pins: Query Entities by `POST /entityOperations/query` as application/ld+json under a body @context defining
/// `ents` for `entities` typed `@id`, with `ents` selecting the type of one created Entity, answers 200 with that
/// Entity; under a body @context defining `coords` for the `GeoJSON` `coordinates` with no `@list` container, a query
/// whose `geoQ` writes `coords` answers 400 `BadRequestData` naming `coordinates`
/// Clause: 5.5.7, 5.7.2, Table 5.2.23-1, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm)
///
/// A type mapping changes nothing for an object, so the selectors under `ents` mean what they mean under `entities`.
/// The term for `coordinates` drops its `@list` container, so the positions expand to a set, which no geometry holds.
#[gtest]
#[tokio::test]
async fn n_qry_ent_9500_a_member_under_a_term_redefining_its_core_term_is_read_as_its_expansion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 50)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let selector = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let query = QueryEntities::builder()
        .entity_type(&selector)
        .method(QueryMethod::Post)
        .format(Lossless::Normalized)
        .build();

    let id_term = under(&broker, r#"{"ents": {"@id": "https://uri.etsi.org/ngsi-ld/entities", "@type": "@id"}}"#)?;
    let posted = id_term.unchecked(&query)?;
    // The query model writes `entities` under its core term only, so its selectors are moved to the term.
    let written: RawJson = str::from_utf8(posted.as_request().body())?.parse()?;
    let document = UncheckedDocument::try_from(written)?.rename_member("entities", "ents");
    let request = posted.document(&document);
    let sent = request.as_request().clone();
    let response = id_term.send_unchecked(request).await?;
    expect_that!(response.status(), eq(StatusCode::OK));
    let page = read_as(&query, &sent, response)?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), contains(has_id(&vehicle_id)));

    let list_free_term = under(&broker, r#"{"coords": "https://purl.org/geojson/vocab#coordinates"}"#)?;
    let posted = list_free_term.unchecked(&query)?;
    // The query model writes a geometry's `coordinates` under its core term only, so the `geoQ` holding the term is
    // written as text.
    let geo_q: RawJson = r#"{"geometry": "Point", "coords": [1.5, 2.5], "georel": "near;maxDistance==10"}"#.parse()?;
    let written: RawJson = str::from_utf8(posted.as_request().body())?.parse()?;
    let document = UncheckedDocument::try_from(written)?.set_member("geoQ", &geo_q);
    let request = posted.document(&document);
    expect_that!(
        &list_free_term.send_unchecked(request).await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("'coordinates'")
    );
    broker.entities().delete(&vehicle_id).send().await?;
    Ok(())
}
