//! The rows a location read returns, and what they decode to.

use crate::{
    entity::mapper::{stored_type_name, stored_uri},
    store_fault::{contract_broken, persistence_failure, undecodable},
};
use andromeda_entity::{
    error::EntityError,
    port::spatial_snapshot::{BoundedChangeRead, ChangeHorizon, EntityLocation, LocationRead},
};
use andromeda_ngsi_ld_geometry::geometry::Geometry;
use andromeda_postgresql_encoding::ewkb::Ewkb;
use sqlx::{FromRow, postgres::PgRow};
use std::num::NonZeroUsize;
use tracing::warn;

/// One row of a location read. The horizon row carries only the horizon, and
/// every entity row carries everything else.
pub(super) type LocationRow = (Option<i64>, Option<Vec<i64>>, Option<String>, Option<Vec<String>>, Option<Vec<u8>>);

/// What some rows of a location read decode to.
pub(super) struct DecodedRows {
    /// The read's horizon, when the rows hold the horizon row.
    pub(super) horizon: Option<ChangeHorizon>,
    /// Every entity the rows hold whose stored form decodes.
    pub(super) locations: Vec<EntityLocation>,
}

/// Read each of `rows` as a [`LocationRow`].
///
/// # Errors
///
/// Returns the driver's error when a row lacks a column or a column does not
/// decode as the row's type.
pub(super) fn location_rows_of(rows: &[PgRow]) -> Result<Vec<LocationRow>, sqlx::Error> {
    rows.iter().map(LocationRow::from_row).collect()
}

/// Decode some rows of a location read, wherever among them the horizon row
/// falls.
pub(super) fn decode_batch(rows: Vec<LocationRow>) -> Result<DecodedRows, EntityError> {
    let mut horizon = None;
    let mut locations = Vec::with_capacity(rows.len());
    for row in rows {
        match row {
            (Some(ceiling), Some(unseen), None, None, None) => {
                record_horizon(&mut horizon, decode_horizon(ceiling, unseen)?)?;
            }
            (None, None, Some(identifier), Some(entity_types), location) => {
                if let Some(location) = decode_location(&identifier, &entity_types, location)? {
                    locations.push(location);
                }
            }
            _malformed => {
                return Err(EntityError::from(contract_broken()));
            }
        }
    }
    Ok(DecodedRows { horizon, locations })
}

/// Decode every row of a location read into the read.
pub(super) fn decode_rows(rows: Vec<LocationRow>) -> Result<LocationRead, EntityError> {
    let DecodedRows { horizon, locations } = decode_batch(rows)?;
    let horizon = horizon.ok_or_else(|| EntityError::from(contract_broken()))?;
    Ok(LocationRead { locations, horizon })
}

/// Keep `found` as the read's horizon. The statement returns one horizon row,
/// so a second breaks its contract.
pub(super) fn record_horizon(horizon: &mut Option<ChangeHorizon>, found: ChangeHorizon) -> Result<(), EntityError> {
    match horizon.replace(found) {
        None => Ok(()),
        Some(_first) => Err(EntityError::from(contract_broken())),
    }
}

/// Decode the horizon row's `xmax` and in-progress transactions.
fn decode_horizon(ceiling: i64, unseen: Vec<i64>) -> Result<ChangeHorizon, EntityError> {
    let position = |position: i64| u64::try_from(position).map_err(|error| EntityError::from(undecodable(&error)));
    Ok(ChangeHorizon::new(
        position(ceiling)?,
        unseen.into_iter().map(position).collect::<Result<_, _>>()?,
    ))
}

/// Decode a change read bounded to `at_most` entities, or report that more
/// changed.
///
/// Counted over the entity rows of every arm the read returned before any is
/// decoded, since the decode skips a row whose stored form no entity could
/// have been written with. An arm cut at its limit holds `at_most` + 1 rows on
/// its own, so a read within the bound is one no arm was cut from.
pub(super) fn decode_bounded_rows(rows: Vec<LocationRow>, at_most: NonZeroUsize) -> Result<BoundedChangeRead, EntityError> {
    if rows.iter().filter(|(_, _, identifier, _, _)| identifier.is_some()).count() > at_most.get() {
        return Ok(BoundedChangeRead::Exceeded);
    }
    decode_rows(rows).map(BoundedChangeRead::Within)
}

/// Decode one entity row, or `None` for a row whose identifier or geometry the
/// store holds in a form no entity could have been written with.
fn decode_location(identifier: &str, entity_types: &[String], location: Option<Vec<u8>>) -> Result<Option<EntityLocation>, EntityError> {
    let entity_id = match stored_uri(identifier) {
        Ok(entity_id) => entity_id,
        Err(error) => {
            warn!(entity = %identifier, %error, "spatial location read skipped an invalid stored entity identifier");
            return Ok(None);
        }
    };
    let location = match location.map(|bytes| Ewkb::try_from(bytes.as_slice()).and_then(|ewkb| Geometry::try_from(&ewkb))) {
        None => None,
        Some(Ok(geometry)) => Some(geometry),
        Some(Err(error)) => {
            warn!(entity = %identifier, %error, "spatial location read skipped an undecodable location");
            return Ok(None);
        }
    };
    let entity_types = entity_types
        .iter()
        .map(String::as_str)
        .map(stored_type_name)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| EntityError::from(persistence_failure(&error)))?;
    Ok(Some(EntityLocation {
        entity_id,
        entity_types,
        location,
    }))
}

#[cfg(test)]
mod tests {
    use crate::entity::port::spatial_snapshot::location_rows::{LocationRow, decode_batch, decode_bounded_rows, decode_rows};
    use andromeda_entity::{
        error::EntityError,
        port::spatial_snapshot::{BoundedChangeRead, ChangeHorizon},
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroUsize;

    /// An entity row naming `id` as a `Vehicle` with no location.
    fn vehicle_row(id: &str) -> LocationRow {
        (None, None, Some(id.to_owned()), Some(vec!["https://example.org/Vehicle".to_owned()]), None)
    }

    /// The horizon row of a read that found nothing in progress.
    fn horizon_row() -> LocationRow {
        (Some(9), Some(Vec::new()), None, None, None)
    }

    #[test]
    fn decoded_rows_give_the_horizon_and_every_location() {
        let read = decode_rows(vec![
            vehicle_row("urn:ngsi-ld:Vehicle:a"),
            (Some(9), Some(vec![4, 7]), None, None, None),
            vehicle_row("urn:ngsi-ld:Vehicle:b"),
        ])
        .expect("well-formed rows");
        assert_eq!(read.horizon, ChangeHorizon::new(9, vec![4, 7]));
        assert_eq!(
            read.locations.iter().map(|location| location.entity_id.clone()).collect::<Vec<Identifier>>(),
            vec![
                "urn:ngsi-ld:Vehicle:a".parse::<Identifier>().expect("a well-formed URI"),
                "urn:ngsi-ld:Vehicle:b".parse().expect("a well-formed URI"),
            ]
        );
    }

    #[test]
    fn a_bounded_read_one_past_its_bound_is_exceeded() {
        let rows = vec![
            horizon_row(),
            vehicle_row("urn:ngsi-ld:Vehicle:a"),
            vehicle_row("urn:ngsi-ld:Vehicle:b"),
            vehicle_row("urn:ngsi-ld:Vehicle:c"),
        ];
        let two = NonZeroUsize::new(2).expect("a positive bound");
        assert!(matches!(decode_bounded_rows(rows.clone(), two), Ok(BoundedChangeRead::Exceeded)));
        let three = NonZeroUsize::new(3).expect("a positive bound");
        assert!(matches!(decode_bounded_rows(rows, three), Ok(BoundedChangeRead::Within(read)) if read.locations.len() == 3));
    }

    #[test]
    fn a_bounded_read_whose_two_arms_each_reach_their_limit_is_exceeded() {
        let rows = vec![
            horizon_row(),
            vehicle_row("urn:ngsi-ld:Vehicle:a"),
            vehicle_row("urn:ngsi-ld:Vehicle:b"),
            vehicle_row("urn:ngsi-ld:Vehicle:c"),
            vehicle_row("urn:ngsi-ld:Vehicle:d"),
            vehicle_row("urn:ngsi-ld:Vehicle:e"),
            vehicle_row("urn:ngsi-ld:Vehicle:f"),
        ];
        let two = NonZeroUsize::new(2).expect("a positive bound");
        assert!(matches!(decode_bounded_rows(rows, two), Ok(BoundedChangeRead::Exceeded)));
    }

    #[test]
    fn a_read_without_its_horizon_row_breaks_the_contract() {
        assert!(matches!(
            decode_rows(vec![vehicle_row("urn:ngsi-ld:Vehicle:a")]),
            Err(EntityError::Persistence(PersistenceFailure::ContractBroken))
        ));
    }

    #[test]
    fn a_read_with_two_horizon_rows_breaks_the_contract() {
        assert!(matches!(
            decode_rows(vec![horizon_row(), vehicle_row("urn:ngsi-ld:Vehicle:a"), horizon_row()]),
            Err(EntityError::Persistence(PersistenceFailure::ContractBroken))
        ));
    }

    #[test]
    fn a_batch_without_the_horizon_row_decodes_its_entities_alone() {
        let decoded = decode_batch(vec![vehicle_row("urn:ngsi-ld:Vehicle:a"), vehicle_row("urn:ngsi-ld:Vehicle:b")]).expect("well-formed rows");
        assert_eq!(decoded.horizon, None);
        assert_eq!(decoded.locations.len(), 2);
    }
}
