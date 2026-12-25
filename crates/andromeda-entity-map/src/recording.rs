//! Recording what a read did to the Entity Map it ran under (clauses 4.3.6.7
//! and 5.5.14).
//!
//! Every read that runs under a map ends the same way, whichever operation it
//! was: a reused map records the maps its sources answered with and sheds the
//! entities this page checked and found no longer matching; a minted one is
//! filled with the entities this broker holds and the ones each source
//! returned, then stored; and a read under no map records nothing. What differs
//! between the operations is only how the entities this broker holds are
//! listed, and what the page established about the ones that match. Those two
//! are the parameters of [`EntityMapService::record_read`].

use crate::{
    contribution::{SourceContribution, answered_in_full, linked_maps},
    error::EntityMapError,
    pruning::PageCheck,
    reuse::EntityMapUse,
    service::EntityMapService,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity_map_fingerprint::WindowComparison;
use std::future::Future;

/// Lists the entities this broker itself contributes to the map a read runs
/// under (clause 5.2.39: the `EntityMapSource` that is not a registration).
///
/// Listing them is not free, because a query pays a pass over its own store for
/// it. The recording therefore asks only in the cases that record them, and the binding
/// that implements this decides how the listing is made and what its failure
/// looks like.
pub trait LocalMapEntities {
    /// How the binding reports a listing it could not make.
    type Error;

    /// The identifiers this broker contributes to the map, for the purpose
    /// `listing` names.
    ///
    /// # Errors
    ///
    /// Whatever the binding reports when the entities cannot be listed, which
    /// for an HTTP binding is the problem response the failure classifies to.
    fn identifiers(&self, listing: MapListing) -> impl Future<Output = Result<Vec<Identifier>, Self::Error>> + Send;
}

/// Why the entities this broker holds are being listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapListing {
    /// For a map being minted: the entities this request matched, which are the
    /// ones the map fixes for the requests that follow (clause 5.5.14).
    Minted,
    /// For the recheck a prepared page performs: of the entities the request
    /// considers, those that match its filters now (clause 4.3.6.7), over the
    /// whole result and not merely the page.
    Rechecked,
}

/// What this page established about which of the map's entities still match
/// (clause 4.3.6.7, clause 5.5.9.3).
///
/// The two readings of a page that decided differ only under `splitEntities`,
/// once a source answered an entity: no single holder then has enough of an
/// entity to decide the match, so the broker applied the deferred filters once
/// over the merged result, and the survivors are the only authority on what
/// still matches. The raw per-source answers are candidates, not matches, so
/// pruning against them would shed nothing. Otherwise each holder decided what
/// it holds itself, and the page this broker cut from its own store is only a
/// part of its matches.
pub enum PageMatches {
    /// Nothing, so the map keeps every identifier it holds. A retrieval applies
    /// no filter: it reads the map only to learn which context sources hold the
    /// one entity it asked for. A query whose `q` asks about a Linked Entity
    /// that a source left unanswered has not judged the entities naming it, and
    /// the page prepared once the source answers does.
    Undecided,
    /// Each holder decided its own entities: the match set is what this broker
    /// still holds (listed as [`MapListing::Rechecked`]) together with every
    /// identifier each source returned.
    PerSource,
    /// `splitEntities` (clause 5.5.9.3): the broker evaluated the deferred `q`,
    /// geoquery and `scopeQ` over the merged local-plus-forwarded result, so the
    /// surviving identifiers are the match set of everything the request
    /// considers.
    Merged(Vec<Identifier>),
}

/// A failure while recording what a read did to the map it ran under.
///
/// The two halves fail in different vocabularies: listing the entities this
/// broker holds is the binding's own operation, while reading and writing the
/// map is this crate's, and neither can classify the other's failure.
#[derive(Debug)]
pub enum RecordingFailure<E> {
    /// The binding could not list the entities this broker contributes.
    LocalEntities(E),
    /// The map store could not be read or written.
    Store(EntityMapError),
}

impl EntityMapService {
    /// Record what a read did to the map it ran under, and answer with that
    /// map's identifier (Table 6.5.3.1-1 `entityMap`).
    ///
    /// Clause 5.5.14: a reused map records the maps its sources answered with
    /// and, when this page decided which entities match over the window the map was
    /// created for, sheds the ones it found no longer matching (clause 4.3.6.7); a minted one names this
    /// broker and every registration that returned an entity, each entity
    /// attributed to the sources that hold it (clause 5.2.39). A read under no
    /// map records nothing and names none.
    ///
    /// # Errors
    ///
    /// [`RecordingFailure::LocalEntities`] when `local` cannot list what this
    /// broker holds, and [`RecordingFailure::Store`] when the map store cannot
    /// be read or written.
    pub async fn record_read<L>(
        &self,
        map_use: EntityMapUse,
        contributions: Vec<SourceContribution>,
        local: &L,
        matches: PageMatches,
    ) -> Result<Option<Identifier>, RecordingFailure<L::Error>>
    where
        L: LocalMapEntities + Sync,
    {
        match map_use {
            EntityMapUse::Reuse { map, considered, window } => {
                self.record_linked_maps(&map.id, linked_maps(&contributions))
                    .await
                    .map_err(RecordingFailure::Store)?;
                // Clause 5.5.14 excepts the temporal query from what a follow-up
                // repeats, so an entity without an instance in another window may
                // still match the request the map stands for.
                match window {
                    WindowComparison::Same => {}
                    WindowComparison::Another => return Ok(Some(map.id)),
                }
                // Clause 5.5.9.3: the entities of a reused map are rechecked
                // while the page is prepared, and the ones that no longer fit
                // the query leave the map instead of being offered to the pages
                // that follow. Clause 5.5.14 lets the request ask about some of
                // them alone, and the others are not checked.
                let consulted = answered_in_full(&contributions);
                let matching = match matches {
                    PageMatches::Undecided => return Ok(Some(map.id)),
                    // Each source decided its own contribution, so the match set
                    // is what the broker still holds plus every identifier a
                    // source returned.
                    PageMatches::PerSource => {
                        let mut matching = local.identifiers(MapListing::Rechecked).await.map_err(RecordingFailure::LocalEntities)?;
                        matching.extend(contributions.into_iter().flat_map(|contribution| contribution.entity_ids));
                        matching
                    }
                    // Clause 5.5.9.3: under `splitEntities` no single source
                    // decided the match, so the survivors of the broker's own
                    // recheck over the merged result are the whole match set, and
                    // the per-source answers are only candidates.
                    PageMatches::Merged(survivors) => survivors,
                };
                self.prune_unmatched(&map, &PageCheck::new(matching, consulted, considered))
                    .await
                    .map_err(RecordingFailure::Store)?;
                Ok(Some(map.id))
            }
            EntityMapUse::Mint(mut map) => {
                map.add_local_entities(local.identifiers(MapListing::Minted).await.map_err(RecordingFailure::LocalEntities)?);
                for contribution in contributions {
                    map.add_contribution(&contribution.registration, contribution.entity_ids, contribution.linked_map);
                }
                self.store(&map).await.map_err(RecordingFailure::Store)?;
                Ok(Some(map.id))
            }
            EntityMapUse::None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        considered_part::ConsideredPart,
        contribution::{AnswerExtent, SourceContribution},
        error::EntityMapError,
        recording::{LocalMapEntities, MapListing, PageMatches, RecordingFailure},
        reuse::EntityMapUse,
        service::EntityMapService,
        store::{EntityMapMutation, EntityMapStoreFuture, entity_map_records::EntityMapRecords},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_map::EntityMap,
        entity_map_fingerprint::{MapRequestKind, QueryFingerprint, RequestFingerprint, WindowComparison},
    };
    use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::Written};
    use andromeda_ngsi_ld_request::query::selection_mut::SelectionMut;
    use chrono::{DateTime, TimeZone, Utc};
    use std::{
        future::{Future, ready},
        sync::{Arc, Mutex},
    };

    /// A store over a vector, deciding liveness by `expiresAt` like the durable
    /// one, so the fold is exercised against real reads and writes.
    #[derive(Default)]
    struct VecStore(Mutex<Vec<EntityMap>>);

    impl EntityMapRecords for VecStore {
        fn insert<'a>(&'a self, map: &'a EntityMap) -> EntityMapStoreFuture<'a, ()> {
            Box::pin(async move {
                let mut maps = self.0.lock().expect("the test store lock is not poisoned");
                maps.retain(|stored| stored.id != map.id);
                maps.push(map.clone());
                Ok(())
            })
        }

        fn get<'a>(&'a self, identifier: &'a Identifier) -> EntityMapStoreFuture<'a, Option<EntityMap>> {
            Box::pin(async move {
                let maps = self.0.lock().expect("the test store lock is not poisoned");
                Ok(maps.iter().find(|map| &map.id == identifier && !map.is_expired()).cloned())
            })
        }

        fn update<'a>(&'a self, _identifier: &'a Identifier, _expires_at: DateTime<Utc>) -> EntityMapStoreFuture<'a, EntityMapMutation> {
            Box::pin(async move { Ok(EntityMapMutation::Missing) })
        }

        fn link<'a>(
            &'a self,
            identifier: &'a Identifier,
            registration: &'a Identifier,
            linked_map: &'a Identifier,
        ) -> EntityMapStoreFuture<'a, EntityMapMutation> {
            Box::pin(async move {
                let mut maps = self.0.lock().expect("the test store lock is not poisoned");
                match maps.iter_mut().find(|map| &map.id == identifier && !map.is_expired()) {
                    Some(map) => {
                        map.link(registration.clone(), linked_map.clone());
                        Ok(EntityMapMutation::Applied)
                    }
                    None => Ok(EntityMapMutation::Missing),
                }
            })
        }

        fn prune<'a>(&'a self, identifier: &'a Identifier, entity_ids: &'a [Identifier]) -> EntityMapStoreFuture<'a, ()> {
            Box::pin(async move {
                let mut maps = self.0.lock().expect("the test store lock is not poisoned");
                if let Some(map) = maps.iter_mut().find(|map| &map.id == identifier && !map.is_expired()) {
                    map.entity_map.retain(|entity_id, _| !entity_ids.contains(entity_id));
                }
                Ok(())
            })
        }

        fn delete<'a>(&'a self, _identifier: &'a Identifier) -> EntityMapStoreFuture<'a, EntityMapMutation> {
            Box::pin(async move { Ok(EntityMapMutation::Missing) })
        }
    }

    /// The identifiers a test says this broker holds, or the failure listing
    /// them reports, recording which purpose the recording asked for.
    struct Local {
        /// What the listing answers with.
        answer: Result<Vec<Identifier>, &'static str>,
        /// The purposes the recording asked for, in order.
        asked: Mutex<Vec<MapListing>>,
    }

    impl Local {
        fn answering(answer: Result<Vec<Identifier>, &'static str>) -> Local {
            Local {
                answer,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked_for(&self) -> Vec<MapListing> {
            self.asked.lock().map_or_default(|asked| asked.clone())
        }
    }

    impl LocalMapEntities for Local {
        type Error = &'static str;

        fn identifiers(&self, listing: MapListing) -> impl Future<Output = Result<Vec<Identifier>, &'static str>> {
            if let Ok(mut asked) = self.asked.lock() {
                asked.push(listing);
            }
            ready(self.answer.clone())
        }
    }

    fn identifier(value: &str) -> Identifier {
        value.parse::<Identifier>().expect("a valid test identifier")
    }

    fn service() -> EntityMapService {
        EntityMapService::new(Arc::new(VecStore::default()))
    }

    fn map_of(id: &str, entity_ids: impl IntoIterator<Item = Identifier>) -> EntityMap {
        let expires_at = Utc.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).single().expect("a valid instant");
        let mut map = EntityMap::local(identifier(id), expires_at, entity_ids);
        map.request_fingerprint = Some(RequestFingerprint::new(QueryFingerprint::new(MapRequestKind::QueryEntities, [0; 32]), [0; 32]));
        map
    }

    /// The reuse of `map` by a request considering the whole of it.
    fn reusing(map: EntityMap) -> EntityMapUse {
        EntityMapUse::Reuse {
            map: Box::new(map),
            considered: ConsideredPart::Whole,
            window: WindowComparison::Same,
        }
    }

    /// Clause 4.3.6.7: a page that applied the request's filters sheds the
    /// entities it checked and found no longer matching.
    #[tokio::test]
    async fn a_filtered_page_sheds_what_it_no_longer_matched() -> Result<(), EntityMapError> {
        let service = service();
        let map = map_of("urn:ngsi-ld:EntityMap:1", [identifier("urn:a"), identifier("urn:b")]);
        service.store(&map).await?;

        let local = Local::answering(Ok(vec![identifier("urn:a")]));
        let recorded = service.record_read(reusing(map), Vec::new(), &local, PageMatches::PerSource).await;
        assert!(matches!(recorded, Ok(Some(_))));

        let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:1")).await?;
        pretty_assertions::assert_eq!(stored.entity_ids().collect::<Vec<_>>(), vec![&identifier("urn:a")]);
        pretty_assertions::assert_eq!(local.asked_for(), vec![MapListing::Rechecked]);
        Ok(())
    }

    /// Clause 5.5.9.3: under `splitEntities` the survivors of the broker's own
    /// recheck over the merged result are the whole match set, so a candidate a
    /// source returned but that no longer matched after the merge is shed, and
    /// the broker does not ask for a per-source local recheck listing.
    #[tokio::test]
    async fn a_split_page_sheds_a_candidate_that_did_not_survive_the_merge() -> Result<(), EntityMapError> {
        let service = service();
        let registration = identifier("urn:ngsi-ld:ContextSourceRegistration:1");
        let mut map = map_of("urn:ngsi-ld:EntityMap:5", [identifier("urn:a")]);
        map.add_remote_entities(&registration, [identifier("urn:remote")]);
        service.store(&map).await?;

        // The source returned `urn:remote` as a candidate, but only `urn:a`
        // survived the deferred filters over the merged result.
        let contributions = vec![SourceContribution {
            registration: registration.clone(),
            entity_ids: vec![identifier("urn:remote")],
            extent: AnswerExtent::InFull,
            linked_map: None,
        }];
        let local = Local::answering(Err("a split page lists nothing to recheck locally"));
        let recorded = service
            .record_read(reusing(map), contributions, &local, PageMatches::Merged(vec![identifier("urn:a")]))
            .await;
        assert!(matches!(recorded, Ok(Some(_))));

        let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:5")).await?;
        pretty_assertions::assert_eq!(stored.entity_ids().collect::<Vec<_>>(), vec![&identifier("urn:a")]);
        assert!(local.asked_for().is_empty(), "a split page does not ask for a local recheck listing");
        Ok(())
    }

    /// Clause 4.3.6.7 removes what does "not match the filters at the time of
    /// checking". An entity a source that failed may hold was not checked,
    /// whether that source holds all of it or a part, and whoever decides the
    /// match. One a source that answered in full left out was.
    #[tokio::test]
    async fn the_entities_of_a_source_that_answered_in_part_stay() -> Result<(), EntityMapError> {
        for matches in [PageMatches::PerSource, PageMatches::Merged(vec![identifier("urn:returned")])] {
            let service = service();
            let [answering, failing] = ["urn:r:answering", "urn:r:failing"].map(identifier);
            let mut map = map_of("urn:ngsi-ld:EntityMap:7", ["urn:local", "urn:in-parts"].map(identifier));
            map.add_remote_entities(&answering, ["urn:gone"].map(identifier));
            map.add_remote_entities(&failing, ["urn:in-parts", "urn:returned", "urn:unanswered"].map(identifier));
            service.store(&map).await?;
            let contribution = |registration: &Identifier, entity_ids, extent| SourceContribution {
                registration: registration.clone(),
                entity_ids,
                extent,
                linked_map: None,
            };
            let contributions = vec![
                contribution(&answering, Vec::new(), AnswerExtent::InFull),
                contribution(&failing, vec![identifier("urn:returned")], AnswerExtent::InPart),
            ];

            let recorded = service
                .record_read(reusing(map), contributions, &Local::answering(Ok(Vec::new())), matches)
                .await;
            assert!(matches!(recorded, Ok(Some(_))));

            let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:7")).await?;
            pretty_assertions::assert_eq!(
                stored.entity_ids().map(Identifier::as_str).collect::<Vec<_>>(),
                ["urn:in-parts", "urn:returned", "urn:unanswered"]
            );
        }
        Ok(())
    }

    /// Clause 5.5.14: a follow-up may name identifiers of its own. This broker
    /// and its sources are then asked for those alone, whoever decides the
    /// match, so the page sheds a named entity that stopped matching and none of
    /// the others.
    #[tokio::test]
    async fn a_page_naming_some_entities_sheds_none_it_did_not_ask_about() -> Result<(), EntityMapError> {
        for matches in [PageMatches::PerSource, PageMatches::Merged(vec![identifier("urn:remote:1")])] {
            let service = service();
            let registration = identifier("urn:ngsi-ld:ContextSourceRegistration:1");
            let mut map = map_of("urn:ngsi-ld:EntityMap:6", ["urn:local:1", "urn:local:2"].map(identifier));
            map.add_remote_entities(&registration, ["urn:remote:1", "urn:remote:2"].map(identifier));
            service.store(&map).await?;
            let contributions = vec![SourceContribution {
                registration,
                entity_ids: vec![identifier("urn:remote:1")],
                extent: AnswerExtent::InFull,
                linked_map: None,
            }];
            let named = EntityConstraint::<Written> {
                ids: ["urn:local:1", "urn:remote:1"].map(identifier).into(),
                ..EntityConstraint::default()
            };
            let mut map_use = reusing(map);
            let mut id = Some(named.ids.clone());
            let selection = SelectionMut {
                id: &mut id,
                id_pattern: None,
                entity_selectors: &mut Vec::new(),
            };
            map_use.hold_selection(&[named], selection);
            let local = Local::answering(Ok(Vec::new()));

            let recorded = service.record_read(map_use, contributions, &local, matches).await;
            assert!(matches!(recorded, Ok(Some(_))));

            let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:6")).await?;
            pretty_assertions::assert_eq!(
                stored.entity_ids().map(Identifier::as_str).collect::<Vec<_>>(),
                ["urn:local:2", "urn:remote:1", "urn:remote:2"]
            );
        }
        Ok(())
    }

    /// Clause 4.3.6.7 removes what does "not match the filters at the time of
    /// checking". A page that decided on none, a retrieval's or one whose `q`
    /// met a source that did not answer, leaves every identifier in the map,
    /// whoever answered it. The maps of its sources are recorded all the same.
    #[tokio::test]
    async fn an_undecided_page_sheds_nothing() -> Result<(), EntityMapError> {
        let service = service();
        let registration = identifier("urn:ngsi-ld:ContextSourceRegistration:1");
        let linked = identifier("urn:ngsi-ld:EntityMap:peer");
        let mut map = map_of("urn:ngsi-ld:EntityMap:2", [identifier("urn:a"), identifier("urn:b")]);
        map.add_remote_entities(&registration, [identifier("urn:remote")]);
        service.store(&map).await?;
        let contributions = vec![SourceContribution {
            registration: registration.clone(),
            entity_ids: Vec::new(),
            extent: AnswerExtent::InFull,
            linked_map: Some(linked.clone()),
        }];

        let local = Local::answering(Err("an undecided page lists nothing"));
        let recorded = service.record_read(reusing(map), contributions, &local, PageMatches::Undecided).await;
        assert!(matches!(recorded, Ok(Some(_))));

        let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:2")).await?;
        pretty_assertions::assert_eq!(stored.entity_ids().count(), 3);
        pretty_assertions::assert_eq!(stored.linked_map_for(&registration), Some(&linked));
        assert!(local.asked_for().is_empty(), "an undecided page lists nothing to recheck");
        Ok(())
    }

    /// Clause 5.5.14 lets a temporal follow-up read another window. What it leaves
    /// out has no instance there, which says nothing of the request the map stands
    /// for, so the map keeps it, whoever decided the match.
    #[tokio::test]
    async fn a_page_over_another_window_sheds_nothing() -> Result<(), EntityMapError> {
        for matches in [PageMatches::PerSource, PageMatches::Merged(Vec::new())] {
            let service = service();
            let map = map_of("urn:ngsi-ld:EntityMap:8", [identifier("urn:a"), identifier("urn:b")]);
            service.store(&map).await?;
            let map_use = EntityMapUse::Reuse {
                map: Box::new(map),
                considered: ConsideredPart::Whole,
                window: WindowComparison::Another,
            };

            let local = Local::answering(Err("a page over another window lists nothing"));
            let recorded = service.record_read(map_use, Vec::new(), &local, matches).await;
            assert!(matches!(recorded, Ok(Some(_))));

            let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:8")).await?;
            pretty_assertions::assert_eq!(stored.entity_ids().count(), 2);
        }
        Ok(())
    }

    /// Clause 5.2.39: a minted map names this broker and every registration
    /// that returned an entity, each entity attributed to the source holding it.
    #[tokio::test]
    async fn a_minted_map_records_the_local_and_the_forwarded_entities() -> Result<(), EntityMapError> {
        let service = service();
        let registration = identifier("urn:ngsi-ld:ContextSourceRegistration:1");
        let linked = identifier("urn:ngsi-ld:EntityMap:peer");
        let contributions = vec![SourceContribution {
            registration: registration.clone(),
            entity_ids: vec![identifier("urn:remote")],
            extent: AnswerExtent::InFull,
            linked_map: Some(linked.clone()),
        }];

        let local = Local::answering(Ok(vec![identifier("urn:local")]));
        let recorded = service
            .record_read(
                EntityMapUse::Mint(Box::new(map_of("urn:ngsi-ld:EntityMap:3", []))),
                contributions,
                &local,
                PageMatches::PerSource,
            )
            .await;
        assert!(matches!(recorded, Ok(Some(_))));

        let stored = service.retrieve(&identifier("urn:ngsi-ld:EntityMap:3")).await?;
        pretty_assertions::assert_eq!(
            stored.entity_ids().collect::<Vec<_>>(),
            vec![&identifier("urn:local"), &identifier("urn:remote")]
        );
        pretty_assertions::assert_eq!(stored.linked_map_for(&registration), Some(&linked));
        pretty_assertions::assert_eq!(local.asked_for(), vec![MapListing::Minted]);
        Ok(())
    }

    /// A read under no map records nothing and names no map, which is what a
    /// plain query that neither referenced nor asked for one does.
    #[tokio::test]
    async fn a_read_under_no_map_records_nothing() {
        let local = Local::answering(Err("no map, nothing to list"));
        let recorded = service().record_read(EntityMapUse::None, Vec::new(), &local, PageMatches::PerSource).await;
        assert!(matches!(recorded, Ok(None)));
    }

    /// A failed listing is reported in the binding's own vocabulary rather than
    /// turned into a map-store failure.
    #[tokio::test]
    async fn a_failed_listing_is_reported_as_the_bindings_own_failure() -> Result<(), EntityMapError> {
        let service = service();
        let local = Local::answering(Err("the store could not be read"));
        let recorded = service
            .record_read(
                EntityMapUse::Mint(Box::new(map_of("urn:ngsi-ld:EntityMap:4", []))),
                Vec::new(),
                &local,
                PageMatches::PerSource,
            )
            .await;
        assert!(matches!(recorded, Err(RecordingFailure::LocalEntities("the store could not be read"))));
        Ok(())
    }
}
