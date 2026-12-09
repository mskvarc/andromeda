//! Values holding the characters of the supported content clause read back as written.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    simplified_matcher::has_value_as_written_at,
    value::object,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Property, Value},
};

/// A text holding each character clause 4.6.4 lists: `<`, `>`, `"`, `'`, `=`, `;`, `(` and `)`.
const LISTED_TEXT: &str = r#"<script>alert("a='b'");</script>"#;

/// A value key holding each character clause 4.6.4 lists.
const LISTED_KEY: &str = r#"a<b>"c'd=e;f(g)"#;

/// Pins: An Entity holding `<`, `>`, `"`, `'`, `=`, `;`, `(` and `)` in a Property value, in a sub-Property value,
/// and in a member and a member key of a structured value is created, and Retrieve Entity in the normalized and the
/// keyValues representation and Query Entities answer every one of those values as written
/// Clause: 4.6.4, 5.7.1, 5.7.2
#[gtest]
#[tokio::test]
async fn n_ent_ret_9044_values_holding_the_listed_characters_read_back_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "listed-characters")?;
    let shop_type = namespace.entity_type("Shop")?;
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(shop_type.clone())
        .property("note", Property::builder(LISTED_TEXT).property("comment", LISTED_TEXT))
        .property("detail", object([("text", Value::from(LISTED_TEXT)), (LISTED_KEY, Value::from(LISTED_TEXT))]))
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let note = property()
        .value_member_as_written([], LISTED_TEXT)
        .sub_attribute("comment", property().value_member_as_written([], LISTED_TEXT));
    let detail = property()
        .value_member_as_written(["text"], LISTED_TEXT)
        .value_member_as_written([LISTED_KEY], LISTED_TEXT);
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let retrieved = json.entities().retrieve(&shop_id).send().await?;
    expect_that!(retrieved.body(), has_attribute("note", note.clone()));
    expect_that!(retrieved.body(), has_attribute("detail", detail.clone()));
    let simplified = json.entities().retrieve_simplified(&shop_id).send().await?;
    expect_that!(simplified.body(), has_value_as_written_at("note", [], LISTED_TEXT));
    expect_that!(simplified.body(), has_value_as_written_at("detail", ["text"], LISTED_TEXT));
    expect_that!(simplified.body(), has_value_as_written_at("detail", [LISTED_KEY], LISTED_TEXT));
    let page = json.entities().query().ids(vec![shop_id]).entity_type(&shop_type).send().await?;
    expect_that!(page.items(), len(eq(1)));
    expect_that!(page.items(), nth(0, has_attribute("note", note)));
    expect_that!(page.items(), nth(0, has_attribute("detail", detail)));
    Ok(())
}
