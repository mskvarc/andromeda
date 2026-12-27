//! What a source registered with `localOnly` is sent of a local subscription
//! (clauses 5.2.34 and 5.5.13), run against a service wired to in-memory doubles.
//! The copy itself is `localOnly`, and no request for it names the `local`
//! parameter, which clause 6.3.18 defines for no Subscription resource.

use crate::{
    copy_members::CopyMember,
    reassembly_harness::{ReassemblyScene, SceneSpec, copy_subscription, identifier, subscribing_source::SubscribingSource},
};
use andromeda_ngsi_ld_model::{registration::ContextSourceRegistration, registration_management::LocalScope};
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use enumset::EnumSet;
use sonic_rs::{JsonValueTrait, Value, json};

/// The registration of the source.
const SOURCE: &str = "urn:ngsi-ld:ContextSourceRegistration:scoped";

/// A scene whose registration store holds `registration`, with the copies
/// `copies` at its source, which holds `held` of each.
async fn scene(registration: ContextSourceRegistration, copies: Vec<ForwardedCopy>, held: EnumSet<CopyMember>) -> ReassemblyScene {
    ReassemblyScene::start(SceneSpec {
        subscription_members: json!({}),
        registrations: vec![registration],
        copies,
        held_members: held,
        ..SceneSpec::default()
    })
    .await
}

/// The `localOnly` of each body in `sent`, `None` for one that does not name it.
fn scopes<'b>(sent: impl IntoIterator<Item = &'b Value>) -> Vec<Option<Value>> {
    sent.into_iter().map(|body| body.get("localOnly").cloned()).collect()
}

#[tokio::test]
async fn a_copy_is_placed_updated_and_deleted_at_a_local_only_source_as_a_local_only_one() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
    let registration = source.stored_scoped(LocalScope::LocalOnly);
    let scene = scene(registration.clone(), Vec::new(), EnumSet::empty()).await;

    scene.place_at(&registration).await.expect("the copy is placed");
    scene.update().await;
    scene.delete_with(async {}).await.expect("the deletion is followed");

    pretty_assertions::assert_eq!(scopes(&source.placed().await), [Some(json!(true))]);
    pretty_assertions::assert_eq!(scopes(source.updated().await.iter().map(|(_, body)| body)), [Some(json!(true))]);
    pretty_assertions::assert_eq!(source.deleted().await.len(), 1);
    pretty_assertions::assert_eq!(source.queries().await, [None, None, None]);
}

#[tokio::test]
async fn a_copy_names_no_scope_where_the_registration_does_not_limit_it() {
    let source = SubscribingSource::start(&identifier(SOURCE)).await;
    for registration in [source.stored(), source.stored_scoped(LocalScope::Cascading)] {
        let scene = scene(registration.clone(), Vec::new(), EnumSet::empty()).await;

        scene.place_at(&registration).await.expect("the copy is placed");
    }

    pretty_assertions::assert_eq!(scopes(&source.placed().await), [None, None]);
}

/// An update is a Fragment, so a copy stays `localOnly` until one names the member
/// as the NGSI-LD Null (clause 5.5.8), and then only where its source may hold it.
#[tokio::test]
async fn an_update_brings_the_scope_of_a_copy_to_that_of_its_registration() {
    let deleted = Some(json!("urn:ngsi-ld:null"));
    for (scope, held, sent) in [
        (LocalScope::LocalOnly, EnumSet::empty(), Some(json!(true))),
        (LocalScope::LocalOnly, EnumSet::only(CopyMember::LocalOnly), Some(json!(true))),
        (LocalScope::Cascading, EnumSet::only(CopyMember::LocalOnly), deleted),
        (LocalScope::Cascading, EnumSet::empty(), None),
    ] {
        let source = SubscribingSource::start(&identifier(SOURCE)).await.advertising_updates();
        let copy = ForwardedCopy {
            registration: identifier(SOURCE),
            remote_subscription: copy_subscription(),
        };
        let scene = scene(source.stored_scoped(scope), vec![copy], held).await;

        scene.update().await;

        let updates = source.updated().await;
        pretty_assertions::assert_eq!(scopes(updates.iter().map(|(_, body)| body)), [sent], "{scope:?} over {held:?}");
    }
}
