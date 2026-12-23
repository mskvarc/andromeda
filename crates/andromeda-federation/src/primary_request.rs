//! What the sources contacted first are asked when an auxiliary one follows
//! them (clauses 4.3.6.2, 5.7.1.4 and 5.7.2.4).
//!
//! The data of an auxiliary source is added "only when an Attribute is not
//! present" in what the others answered, and the `datasetId`s keep instances of
//! the merged Entity afterwards. A source that keeps the named datasets itself
//! leaves out an Attribute it has in another one, and the auxiliary source's
//! would join as if nobody else had it. So the sources of the primary phase are
//! asked for every dataset where an auxiliary registration matched, in the same
//! number of requests, and an auxiliary source for the named ones.
//!
//! Such a request is not the one the client sent, and an `EntityMap` holds every
//! request under it to the parameters of the first (clause 5.5.14). The map
//! names the sources that answered with an Entity, so an auxiliary one that did
//! not matches the first request and none that follow, and the same source
//! would be asked under one map with and without the `datasetId`s. It is told
//! of no map while it is asked without them.

use crate::{forwarded_query::client_query::ClientQuery, matched_registrations::PhasedRegistrations, request::EntityMapInUse, split_entities::SplitEntities};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::parameters::EntityQueryParameters};
use std::borrow::Cow;

/// What the sources of the primary phase of a read are asked.
#[derive(Debug, Clone)]
pub struct PrimaryRequest<'a, P: Clone> {
    /// The client's parameters, without their `datasetId`s where an auxiliary
    /// source follows.
    pub params: Cow<'a, P>,
    /// The `EntityMap` the read runs under, as these sources are told of it.
    pub entity_map: EntityMapInUse<'a>,
}

impl PhasedRegistrations {
    /// What the primary sources of the query `params`, run under `split` and
    /// `entity_map`, are asked.
    #[must_use]
    pub fn primary_query<'a>(
        &self,
        params: &'a EntityQueryParameters,
        split: SplitEntities,
        entity_map: EntityMapInUse<'a>,
    ) -> PrimaryRequest<'a, EntityQueryParameters> {
        let client = ClientQuery::EntityQuery(params);
        self.primary_request(
            params,
            client.forwarded_dataset_ids(split),
            EntityQueryParameters::over_every_dataset,
            entity_map,
        )
    }

    /// What the primary sources of the retrieval `params`, run under
    /// `entity_map`, are asked.
    #[must_use]
    pub fn primary_retrieval<'a>(&self, params: &'a GetEntityParams, entity_map: EntityMapInUse<'a>) -> PrimaryRequest<'a, GetEntityParams> {
        self.primary_request(params, params.dataset_id.as_deref(), GetEntityParams::over_every_dataset, entity_map)
    }

    /// What the primary sources of `params` are asked, `named` being the
    /// `datasetId`s the request would name and `over_every_dataset` the same
    /// parameters without them.
    fn primary_request<'a, P: Clone>(
        &self,
        params: &'a P,
        named: Option<&[DatasetSelector]>,
        over_every_dataset: impl FnOnce(&P) -> P,
        entity_map: EntityMapInUse<'a>,
    ) -> PrimaryRequest<'a, P> {
        if self.auxiliary.is_empty() || named.is_none_or(<[DatasetSelector]>::is_empty) {
            return PrimaryRequest {
                params: Cow::Borrowed(params),
                entity_map,
            };
        }
        PrimaryRequest {
            params: Cow::Owned(over_every_dataset(params)),
            entity_map: entity_map.unnamed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{matched_registrations::PhasedRegistrations, request::EntityMapInUse, split_entities::SplitEntities};
    use andromeda_ngsi_ld_model::{entity_map::EntityMap, registration::ContextSourceRegistration};
    use andromeda_ngsi_ld_request::{entity::GetEntityParams, query::entity::parameters::EntityQueryParameters};
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    fn registration(mode: &str) -> ContextSourceRegistration {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:ContextSourceRegistration:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "Vehicle"}]}],
            "mode": mode,
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("a valid registration")
    }

    /// The registrations of a read an inclusive source answers, and an
    /// auxiliary one where `followed` says so.
    fn matched(followed: bool) -> PhasedRegistrations {
        PhasedRegistrations {
            primary: vec![registration("inclusive")],
            auxiliary: followed.then(|| registration("auxiliary")).into_iter().collect(),
        }
    }

    fn map() -> EntityMap {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:EntityMap:1",
            "type": "EntityMap",
            "expiresAt": "2030-01-01T00:00:00Z",
            "entityMap": {},
            "linkedMaps": {}
        }))
        .expect("a valid entity map")
    }

    /// Clause 4.3.6.2: whether an auxiliary Attribute joins is decided by what
    /// the other sources hold in any dataset, so they are asked for all of it,
    /// and told of no map, whose requests all name the `datasetId`s.
    #[test]
    fn the_primary_sources_are_asked_for_every_dataset_where_an_auxiliary_one_follows() {
        let map = map();
        for (raw, split, followed, named) in [
            ("datasetId=@none", SplitEntities::Complete, true, false),
            ("datasetId=@none", SplitEntities::Split, true, false),
            ("datasetId=@none&attrs=speed", SplitEntities::Complete, true, false),
            ("datasetId=@none", SplitEntities::Complete, false, true),
        ] {
            let query: EntityQueryParameters = serde_urlencoded::from_str(raw).expect("a valid query");
            let asked = matched(followed).primary_query(&query, split, EntityMapInUse::Minting(&map));
            assert_eq!(asked.params.dataset_id.is_some(), named, "{raw} under {split:?}");
            assert_eq!(asked.params.attrs, query.attrs, "{raw} under {split:?}");
            assert_eq!(matches!(asked.entity_map, EntityMapInUse::Minting(_)), named, "{raw} under {split:?}");

            let retrieval: GetEntityParams = serde_urlencoded::from_str(raw).expect("a valid retrieval");
            let asked = matched(followed).primary_retrieval(&retrieval, EntityMapInUse::Referenced(&map));
            assert_eq!(asked.params.dataset_id.is_some(), named, "{raw}");
            assert!(asked.entity_map.referenced().is_some(), "the map still fixes the sources");
        }
    }

    /// A read naming no `datasetId`, and a split query whose filter keeps them
    /// here in any case, is asked as the client sent it.
    #[test]
    fn a_request_that_names_no_dataset_to_its_sources_is_left_as_it_is() {
        let map = map();
        for (raw, split) in [("attrs=speed", SplitEntities::Complete), ("datasetId=@none&q=speed%3E1", SplitEntities::Split)] {
            let query: EntityQueryParameters = serde_urlencoded::from_str(raw).expect("a valid query");
            let asked = matched(true).primary_query(&query, split, EntityMapInUse::Minting(&map));
            assert_eq!(asked.params.dataset_id, query.dataset_id, "{raw}");
            assert!(matches!(asked.entity_map, EntityMapInUse::Minting(_)), "{raw}");
        }
    }
}
