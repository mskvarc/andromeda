//! What a read does about Entity Maps (clause 5.5.14, clauses 5.7.1.4 to
//! 5.7.4.4, Table 6.4.3.2-3).
//!
//! A request may reference a map and may ask for one. A live referenced map
//! is used and echoed, never minted again; a referenced map that expired or
//! never existed "yields no inference" and a new one is created whether or
//! not the request asked; a request that asks for a map and references none
//! gets one minted. Table 6.4.3.2-3 answers 201 exactly when a map was
//! "(re)created".

use crate::{considered_part::ConsideredPart, error::EntityMapError, query_scoping::hold_selection_to_map, service::ReferencedEntityMap};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    entity_map::EntityMap,
    entity_map_fingerprint::{RequestFingerprint, WindowComparison},
};
use andromeda_ngsi_ld_query::{entity_constraint::EntityConstraint, name_stage::NameStage};
use andromeda_ngsi_ld_request::query::selection_mut::SelectionMut;

/// Whether the request asked for the map's location (Table 6.4.3.2-1 `entityMap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityMapFlag {
    /// `entityMap=true`.
    Requested,
    /// `entityMap` absent or `false`.
    NotRequested,
}

impl EntityMapFlag {
    /// Read the optional boolean request parameter.
    #[must_use]
    pub const fn from_parameter(value: Option<bool>) -> EntityMapFlag {
        match value {
            Some(true) => EntityMapFlag::Requested,
            Some(false) | None => EntityMapFlag::NotRequested,
        }
    }

    /// Whether a read asking for a map as this flag says runs under one:
    /// unless it references none and asks for none, it reuses or mints one, so
    /// only then is its request fingerprinted.
    #[must_use]
    pub const fn involves_a_map(self, referenced: Option<&Identifier>) -> bool {
        match (referenced, self) {
            (None, EntityMapFlag::NotRequested) => false,
            (Some(_), EntityMapFlag::Requested | EntityMapFlag::NotRequested) | (None, EntityMapFlag::Requested) => true,
        }
    }
}

/// The map a read operates under.
#[derive(Debug)]
pub enum EntityMapUse {
    /// A live referenced map: it fixes the entities and sources considered
    /// and is echoed back; the response is a 200.
    Reuse {
        /// The map.
        map: Box<EntityMap>,
        /// The entities of it the request considers, the only ones a page
        /// prepared for the request may shed.
        considered: ConsideredPart,
        /// Whether the request reads the window the map was created for. Over another
        /// one an entity left out may still match the request the map stands for.
        window: WindowComparison,
    },
    /// No live map is in play and one is wanted: the map is minted before
    /// the read, so every forwarded request can carry its location, filled
    /// after it and stored; the response is a 201 where the binding defines
    /// one.
    Mint(Box<EntityMap>),
    /// No map is referenced and none is wanted.
    None,
}

impl EntityMapUse {
    /// Decide from the referenced map, if the request named one, and the flag,
    /// minting the fresh map with `mint` when one is wanted. `fingerprint`
    /// describes the request.
    ///
    /// # Errors
    ///
    /// Whatever `mint` reports when no live map is in play and one has to be
    /// created, which is [`EntityMapError::Invariant`] when the minted
    /// identifier is not a valid URI.
    pub fn decide(
        referenced: Option<ReferencedEntityMap>,
        flag: EntityMapFlag,
        fingerprint: &RequestFingerprint,
        mint: impl FnOnce() -> Result<EntityMap, EntityMapError>,
    ) -> Result<EntityMapUse, EntityMapError> {
        Ok(match referenced {
            Some(ReferencedEntityMap::Live(map)) => EntityMapUse::Reuse {
                window: fingerprint.compare_window(map.request_fingerprint.as_ref()),
                map,
                considered: ConsideredPart::Whole,
            },
            Some(ReferencedEntityMap::Unavailable) => EntityMapUse::Mint(Box::new(mint()?)),
            None if flag.involves_a_map(None) => EntityMapUse::Mint(Box::new(mint()?)),
            None => EntityMapUse::None,
        })
    }

    /// Hold the entity `selection` of a query to the live map the query runs
    /// under, if it reuses one, and note which entities of the map the query
    /// considers by the selectors `written`: its own, before the map narrows
    /// them.
    pub fn hold_selection<S: NameStage>(&mut self, written: &[EntityConstraint<S>], selection: SelectionMut<'_>) {
        match self {
            EntityMapUse::Reuse { map, considered, .. } => {
                *considered = ConsideredPart::of(map, written);
                hold_selection_to_map(map, selection);
            }
            EntityMapUse::Mint(_) | EntityMapUse::None => {}
        }
    }

    /// Whether the read ends by creating a map.
    #[must_use]
    pub const fn mints(&self) -> bool {
        matches!(self, EntityMapUse::Mint(_))
    }

    /// The live map the read runs under, if it reuses one.
    #[must_use]
    pub fn reused(&self) -> Option<&EntityMap> {
        match self {
            EntityMapUse::Reuse { map, .. } => Some(map),
            EntityMapUse::Mint(_) | EntityMapUse::None => None,
        }
    }

    /// The map the read is minting, if it mints one.
    #[must_use]
    pub fn minting(&self) -> Option<&EntityMap> {
        match self {
            EntityMapUse::Mint(map) => Some(map),
            EntityMapUse::Reuse { .. } | EntityMapUse::None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::EntityMapError,
        reuse::{EntityMapFlag, EntityMapUse},
        service::ReferencedEntityMap,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_map::EntityMap,
        entity_map_fingerprint::{MapRequestKind, QueryFingerprint, RequestFingerprint, WindowComparison},
    };
    use chrono::{TimeZone, Utc};

    fn map(id: &str) -> EntityMap {
        EntityMap::local(
            id.parse().expect("valid URI"),
            Utc.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).single().expect("valid instant"),
            [],
        )
    }

    /// A query whose temporal query digests to `window`.
    fn request(window: Option<[u8; 32]>) -> RequestFingerprint {
        RequestFingerprint::new(QueryFingerprint::new(MapRequestKind::QueryTemporal, [0; 32]), [0; 32]).over_window(window)
    }

    /// Clause 5.5.14 lets a follow-up read another window than the request that
    /// created the map. A map that does not say which it was created for is not taken
    /// for one of the same, unless the follow-up reads none either.
    #[test]
    fn a_reused_map_knows_whether_the_request_reads_its_window() -> Result<(), EntityMapError> {
        for (created, follow_up, expected) in [
            (Some(request(Some([1; 32]))), request(Some([1; 32])), WindowComparison::Same),
            (Some(request(Some([1; 32]))), request(Some([2; 32])), WindowComparison::Another),
            (Some(request(None)), request(Some([1; 32])), WindowComparison::Another),
            (None, request(Some([1; 32])), WindowComparison::Another),
            (None, request(None), WindowComparison::Same),
        ] {
            let mut referenced = map("urn:ngsi-ld:EntityMap:live");
            referenced.request_fingerprint = created;
            let referenced = ReferencedEntityMap::Live(Box::new(referenced));
            let decided = EntityMapUse::decide(Some(referenced), EntityMapFlag::NotRequested, &follow_up, || Ok(fresh()))?;
            assert!(
                matches!(decided, EntityMapUse::Reuse { window, .. } if window == expected),
                "{created:?} {follow_up:?}"
            );
        }
        Ok(())
    }

    fn live() -> ReferencedEntityMap {
        ReferencedEntityMap::Live(Box::new(map("urn:ngsi-ld:EntityMap:live")))
    }

    fn fresh() -> EntityMap {
        map("urn:ngsi-ld:EntityMap:fresh")
    }

    /// A read referencing no map and asking for none runs under none, and
    /// every other read reuses or mints one.
    #[test]
    fn only_a_read_referencing_or_asking_for_a_map_involves_one() {
        let referenced: Identifier = "urn:ngsi-ld:EntityMap:live".parse().expect("valid URI");
        assert!(!EntityMapFlag::NotRequested.involves_a_map(None));
        assert!(EntityMapFlag::Requested.involves_a_map(None));
        assert!(EntityMapFlag::NotRequested.involves_a_map(Some(&referenced)));
        assert!(EntityMapFlag::Requested.involves_a_map(Some(&referenced)));
    }

    #[test]
    fn the_flag_reads_the_optional_parameter() {
        pretty_assertions::assert_eq!(EntityMapFlag::from_parameter(Some(true)), EntityMapFlag::Requested);
        pretty_assertions::assert_eq!(EntityMapFlag::from_parameter(Some(false)), EntityMapFlag::NotRequested);
        pretty_assertions::assert_eq!(EntityMapFlag::from_parameter(None), EntityMapFlag::NotRequested);
    }

    /// The decision table of clause 5.5.14 and Table 6.4.3.2-3: a live map
    /// is reused whatever the flag, an unavailable one is replaced whatever
    /// the flag, and without a reference the flag alone decides.
    #[test]
    fn a_live_map_is_reused_and_never_re_minted() -> Result<(), EntityMapError> {
        for flag in [EntityMapFlag::Requested, EntityMapFlag::NotRequested] {
            let decided = EntityMapUse::decide(Some(live()), flag, &request(None), || Ok(fresh()))?;
            assert!(matches!(&decided, EntityMapUse::Reuse { map, .. } if map.id.as_str() == "urn:ngsi-ld:EntityMap:live"));
            assert!(!decided.mints());
            assert!(decided.reused().is_some());
            assert!(decided.minting().is_none());
        }
        Ok(())
    }

    #[test]
    fn an_unavailable_map_is_recreated_whatever_the_flag() -> Result<(), EntityMapError> {
        for flag in [EntityMapFlag::Requested, EntityMapFlag::NotRequested] {
            let decided = EntityMapUse::decide(Some(ReferencedEntityMap::Unavailable), flag, &request(None), || Ok(fresh()))?;
            assert!(decided.mints());
            assert!(decided.reused().is_none());
            pretty_assertions::assert_eq!(decided.minting().map(|map| map.id.as_str()), Some("urn:ngsi-ld:EntityMap:fresh"));
        }
        Ok(())
    }

    #[test]
    fn without_a_reference_the_flag_decides() -> Result<(), EntityMapError> {
        assert!(EntityMapUse::decide(None, EntityMapFlag::Requested, &request(None), || Ok(fresh()))?.mints());
        assert!(matches!(
            EntityMapUse::decide(None, EntityMapFlag::NotRequested, &request(None), || Ok(fresh()))?,
            EntityMapUse::None
        ));
        Ok(())
    }
}
