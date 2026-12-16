//! Context-source registration deletion policy (ETSI GS CIM 009 clause 5.9.4).
//!
//! The store deletes the registration as it holds it, after every update of it
//! committed before, and returns it with the records of the copies held at its
//! context source that went with it. The change is announced and the copies
//! are torn down from what it returns, so both act on the registration the
//! deletion removed.

use crate::{RegistrationService, error::RegistrationError, store::removed_registration::DeletedRegistration};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::notification::{CsrChange, CsrChangeEvent};

impl RegistrationService {
    /// Delete a registration by URI.
    ///
    /// # Errors
    ///
    /// Returns [`RegistrationError::NotFound`] when no unexpired registration
    /// carries `id`, and [`RegistrationError::Persistence`] when the store
    /// rejects the deletion. A removal hook that cannot finish its teardown
    /// reports that itself: the registration is deleted either way.
    pub async fn delete(&self, id: &Identifier) -> Result<(), RegistrationError> {
        let DeletedRegistration { revision, removed } = self.repo.delete(id).await?.require_applied(id)?;
        self.census.release(1);
        if let Some(hook) = self.removal_hook.as_deref() {
            hook.removed(&removed).await;
        }
        self.emit_csr_change(CsrChangeEvent {
            csr_id: id.clone(),
            change: CsrChange::Deleted {
                before: Box::new(removed.registration),
            },
            revision,
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        RegistrationChangeSink,
        error::RegistrationError,
        fixed_store::{FixedStore, registration},
        registration_census::RegistrationCensus,
        removal_hook::RegistrationRemovalHook,
        service_fixture::{RecordingSink, offline_engine, service_counting, service_over},
        store::{
            RegistrationStore,
            removed_registration::{ForwardedSubscriptionCopy, RemovedRegistration},
        },
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{notification::CsrChange, registration::ContextSourceRegistration};
    use futures::future::BoxFuture;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;
    use std::sync::{Arc, Mutex};

    const REGISTRATION_ID: &str = "urn:ngsi-ld:ContextSourceRegistration:removed";

    /// What the hook was handed, with how many rows the store had deleted
    /// when it was.
    #[derive(Debug, PartialEq, Eq)]
    struct HandedRemoval {
        /// How many registrations the store had deleted.
        rows_deleted: usize,
        /// The endpoint of the registration handed over.
        endpoint: String,
        /// The copies handed over.
        forwarded: Vec<ForwardedSubscriptionCopy>,
    }

    /// A hook that logs every removal it is handed against the store's
    /// deletion log.
    struct RecordingHook {
        store: Arc<FixedStore>,
        removals: Mutex<Vec<HandedRemoval>>,
    }

    impl RecordingHook {
        fn over(store: &Arc<FixedStore>) -> Arc<RecordingHook> {
            Arc::new(RecordingHook {
                store: Arc::clone(store),
                removals: Mutex::new(Vec::new()),
            })
        }
    }

    impl RegistrationRemovalHook for RecordingHook {
        fn removed<'life0, 'life1, 'async_trait>(&'life0 self, removed: &'life1 RemovedRegistration) -> BoxFuture<'async_trait, ()>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
        {
            self.removals.lock().expect("removal log").push(HandedRemoval {
                rows_deleted: self.store.deleted().len(),
                endpoint: removed.registration.access.endpoint.to_string(),
                forwarded: removed.forwarded.clone(),
            });
            Box::pin(async {})
        }
    }

    fn forwarded_copy() -> ForwardedSubscriptionCopy {
        ForwardedSubscriptionCopy {
            local_subscription: "urn:ngsi-ld:Subscription:local".parse().expect("valid URI"),
            remote_subscription: "urn:ngsi-ld:Subscription:remote".parse().expect("valid URI"),
        }
    }

    fn removed_registration() -> ContextSourceRegistration {
        registration(REGISTRATION_ID, "inclusive", &json!([{"entities": [{"type": "https://example.org/Vehicle"}]}]))
    }

    /// Clause 5.9.4 with clause 5.8.1.4: the copies the store removed with the
    /// registration are handed to the hook, unchanged, once the row is gone.
    #[tokio::test]
    async fn a_deletion_hands_the_hook_the_copies_the_store_removed_once_the_row_is_gone() {
        let store = Arc::new(FixedStore::new(vec![removed_registration()]).forwarding(vec![forwarded_copy()]));
        let hook = RecordingHook::over(&store);
        let service = service_over(Arc::clone(&store) as Arc<dyn RegistrationStore>, offline_engine(), None)
            .with_removal_hook(Arc::clone(&hook) as Arc<dyn RegistrationRemovalHook>);

        let id: Identifier = REGISTRATION_ID.parse().expect("valid URI");
        service.delete(&id).await.expect("the registration is deleted");

        assert_eq!(store.deleted(), vec![id]);
        assert_eq!(
            *hook.removals.lock().expect("removal log"),
            vec![HandedRemoval {
                rows_deleted: 1,
                endpoint: "https://peer.example.org".to_owned(),
                forwarded: vec![forwarded_copy()],
            }]
        );
    }

    /// Clause 5.11.7 notifies each change as it was made, so a deletion
    /// announces, and tears down at its context source, the registration as
    /// the store removed it, which an update may have moved to another
    /// endpoint since a read made outside the deletion.
    #[tokio::test]
    async fn a_deletion_announces_and_tears_down_the_registration_as_the_store_removed_it() {
        let mut moved = removed_registration();
        moved.access.endpoint = "https://moved.example.org".parse().expect("a dereferenceable URI");
        let store = Arc::new(
            FixedStore::new(vec![removed_registration()])
                .changed_meanwhile(vec![moved])
                .forwarding(vec![forwarded_copy()]),
        );
        let hook = RecordingHook::over(&store);
        let sink = Arc::new(RecordingSink::default());
        let service = service_over(
            Arc::clone(&store) as Arc<dyn RegistrationStore>,
            offline_engine(),
            Some(Arc::clone(&sink) as Arc<dyn RegistrationChangeSink>),
        )
        .with_removal_hook(Arc::clone(&hook) as Arc<dyn RegistrationRemovalHook>);

        service
            .delete(&REGISTRATION_ID.parse().expect("valid URI"))
            .await
            .expect("the registration is deleted");

        let removals = hook.removals.lock().expect("removal log");
        let endpoints: Vec<&str> = removals.iter().map(|removal| removal.endpoint.as_str()).collect();
        assert_eq!(endpoints, vec!["https://moved.example.org"]);
        let events = sink.0.lock().expect("event log");
        let [event] = events.as_slice() else {
            panic!("one change event, got {events:?}");
        };
        let CsrChange::Deleted { before } = &event.change else {
            panic!("a deletion event, got {:?}", event.change);
        };
        assert_eq!(before.access.endpoint.to_string(), "https://moved.example.org");
    }

    /// Deleting an unknown registration is `ResourceNotFound` (clause 5.9.4.4),
    /// and the hook is handed nothing.
    #[tokio::test]
    async fn deleting_an_unknown_registration_hands_the_hook_nothing() {
        let store = Arc::new(FixedStore::new(Vec::new()));
        let hook = RecordingHook::over(&store);
        let service = service_over(Arc::clone(&store) as Arc<dyn RegistrationStore>, offline_engine(), None)
            .with_removal_hook(Arc::clone(&hook) as Arc<dyn RegistrationRemovalHook>);

        let id: Identifier = "urn:ngsi-ld:ContextSourceRegistration:unknown".parse().expect("valid URI");
        let outcome = service.delete(&id).await;

        assert!(matches!(outcome, Err(RegistrationError::NotFound { .. })), "{outcome:?}");
        assert!(hook.removals.lock().expect("removal log").is_empty());
    }

    #[tokio::test]
    async fn a_deleted_registration_is_no_longer_counted() {
        let store = Arc::new(FixedStore::new(vec![removed_registration()]));
        let census = RegistrationCensus::new(1);
        let service = service_counting(store as Arc<dyn RegistrationStore>, census.clone(), offline_engine(), None);

        let id: Identifier = REGISTRATION_ID.parse().expect("valid URI");
        service.delete(&id).await.expect("the registration is deleted");

        assert!(census.holds_none());
    }

    /// A deletion that finds nothing removes nothing, so every registration
    /// the store holds stays counted.
    #[tokio::test]
    async fn deleting_an_unknown_registration_keeps_the_count() {
        let census = RegistrationCensus::new(1);
        let service = service_counting(
            Arc::new(FixedStore::new(Vec::new())) as Arc<dyn RegistrationStore>,
            census.clone(),
            offline_engine(),
            None,
        );

        let id: Identifier = "urn:ngsi-ld:ContextSourceRegistration:unknown".parse().expect("valid URI");
        let outcome = service.delete(&id).await;

        assert!(matches!(outcome, Err(RegistrationError::NotFound { .. })), "{outcome:?}");
        assert_eq!(census.release(0), 1);
    }
}
