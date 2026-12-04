//! A value holding a key spelled as a keyword JSON-LD expansion drops from a node object is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType, Value},
};

/// The keywords JSON-LD 1.1 expansion gives no expanded value in a node object.
const DROPPED: [&str; 12] = [
    "@base",
    "@container",
    "@direction",
    "@import",
    "@json",
    "@language",
    "@none",
    "@prefix",
    "@propagate",
    "@protected",
    "@version",
    "@vocab",
];

/// Pins: Create Entity with the Property p whose value is `{K: "x", "name": "y"}`, for each K of `@base`, `@container`,
/// `@direction`, `@import`, `@json`, `@language`, `@none`, `@prefix`, `@propagate`, `@protected`, `@version` and
/// `@vocab`, answers 400 `BadRequestData` naming /p/value/K, and the Entity is not created
/// Clause: 4.6.4, 5.5.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 keeps on a node object only terms, IRIs and the
/// keywords `@id`, `@type`, `@graph`, `@included`, `@reverse`, `@index` and `@nest` (section 9.2), so expansion drops
/// these twelve with the member they carry; Andromeda refuses each with `BadRequestData` naming where it stands rather
/// than store a value without it
#[gtest]
#[tokio::test]
async fn o_ent_cre_9551_a_value_holding_a_keyword_expansion_drops_from_a_node_object_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_type = namespace.entity_type("Shop")?;
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for (position, keyword) in DROPPED.into_iter().enumerate() {
        let shop_id = namespace.urn("Shop", position)?;
        let shop = Entity::builder()
            .id(shop_id.clone())
            .entity_type(shop_type.clone())
            .property("p", object([(keyword, Value::from("x")), ("name", Value::from("y"))]))
            .build()?;
        let answer = broker.with_responses().entities().create(&shop).send().await;
        expect_that!(
            &answer,
            problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing(&format!("/p/value/{keyword}")),
            "{keyword}"
        );
        let retrieved = json.entities().retrieve(&shop_id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{keyword}");
    }
    Ok(())
}
