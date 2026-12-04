//! A followed page presents the base of the client's own context.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, based_context},
    broker,
    namespace::Namespace,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept, operation::QueryMethod},
    model::NgsiLdMediaType,
};

/// Pins: two Query Entities requests by POST as application/ld+json with limit 1 over two Entities of one type, one
/// under the body @context `[{"@base": <first base>}, core]` and one under `[{"@base": <second base>}, core]`, each
/// answer a page whose next link, followed with no @context of its own, answers the other Entity with the @context its
/// own post was made under, its `@base` entry included
/// Clause: 5.5.7, 6.3.6, 6.3.10
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9018_a_followed_page_presents_the_base_of_the_clients_own_context() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    broker.entities().create(&ids.entity(&ids.e2, None)?).send().await?.done()?;
    let bases = [ids.base().to_owned(), format!("https://test.andromeda/{namespace}/other-things/")];
    let json_ld = broker.with_accept(Accept::new(NgsiLdMediaType::JsonLd));
    for base in &bases {
        let context = based_context(Some(base))?;
        let posting = json_ld.with_context(context.clone())?.with_context_delivery(ContextDelivery::LdJsonBody);
        let first = posting
            .entities()
            .query()
            .method(QueryMethod::Post)
            .entity_type(&ids.entity_type)
            .limit(1)
            .send()
            .await?;
        expect_that!(first.items(), len(eq(1)), "{base}");
        let second = json_ld.send(&first.next_page().or_fail()?).await?;
        expect_that!(second.items(), len(eq(1)), "{base}");
        let entity = second.items().first().or_fail()?;
        expect_that!(entity.context.as_ref(), some(eq(&context)), "{base}");
    }
    Ok(())
}
