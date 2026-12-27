//! The `bbox` and the foreign members a sealed release kept beside a
//! registration's geometry only in its Context Source Property document are
//! held in the member column of that geometry. A geometry written without
//! either, an absent geometry and a document geometry whose positions the row
//! does not store leave the column empty, and the checks on the three member
//! columns are validated.

use crate::fixtures::{
    database_catalog::constraint_validations,
    registrations::{client_registration, insert_located_registration, insert_registration, written_document},
    rehearsal::at,
    statements::read_documents,
    test_error::UpgradeTestError,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The identifier of the registration storing a `location` and an
/// `observationSpace`.
const LOCATED: &str = "urn:ngsi-ld:ContextSourceRegistration:located";

/// The identifier of the registration declaring no geometry.
const PLAIN: &str = "urn:ngsi-ld:ContextSourceRegistration:plain";

/// The identifier of the registration whose row stores the positions of its
/// `observationSpace` but not those of the `location` its document holds.
const UNSTORED: &str = "urn:ngsi-ld:ContextSourceRegistration:unstored";

/// The positions of the `location` of [`LOCATED`], as well-known text.
const SQUARE: &str = "POLYGON((0 0,1 0,1 1,0 1,0 0))";

/// The positions of the `observationSpace` of [`LOCATED`], as well-known text.
const POINT: &str = "POINT(2 3)";

/// The positions of the `observationSpace` of [`UNSTORED`], as well-known
/// text.
const OTHER_POINT: &str = "POINT(4 5)";

/// The checks on the member columns, in name order.
const MEMBER_CHECKS: [&str; 3] = [
    "chk_csr_location_members",
    "chk_csr_observation_space_members",
    "chk_csr_operation_space_members",
];

/// The registration `id` as a client writes it, declaring each geometry of
/// `geometries` under its name.
fn registration(id: &str, geometries: Vec<(&str, Value)>) -> Value {
    let mut registration = client_registration(id);
    for (member, geometry) in geometries {
        registration[member] = geometry;
    }
    registration
}

/// The members beside a stored geometry move into its member column, and
/// nothing else does: the `location` of [`UNSTORED`] carries a member its row
/// stores no positions for, so its column stays empty.
async fn the_stored_members_move_into_the_member_columns(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let located = registration(
        LOCATED,
        vec![
            (
                "location",
                json!({
                    "type": "Polygon",
                    "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]],
                    "bbox": [0, 0, 1, 1],
                    "title": "square"
                }),
            ),
            ("observationSpace", json!({"type": "Point", "coordinates": [2, 3]})),
        ],
    );
    let unstored = registration(
        UNSTORED,
        vec![
            ("location", json!({"type": "Point", "coordinates": [4, 5], "title": "unstored"})),
            ("observationSpace", json!({"type": "Point", "coordinates": [4, 5]})),
        ],
    );
    insert_located_registration(database.pool(), LOCATED, &written_document(&located)?, Some(SQUARE), Some(POINT)).await?;
    insert_registration(database.pool(), PLAIN, &written_document(&registration(PLAIN, Vec::new()))?).await?;
    insert_located_registration(database.pool(), UNSTORED, &written_document(&unstored)?, None, Some(OTHER_POINT)).await?;

    database.migrate_to_current().await?;

    let pool = database.pool();
    let locations = read_documents(pool, "context_source_registrations", "location_members", "id", None).await?;
    let observation_spaces = read_documents(pool, "context_source_registrations", "observation_space_members", "id", None).await?;
    let operation_spaces = read_documents(pool, "context_source_registrations", "operation_space_members", "id", None).await?;
    assert_eq!(locations, vec![Some(json!({"bbox": [0, 0, 1, 1], "title": "square"})), None, None]);
    assert_eq!(observation_spaces, vec![None, None, None]);
    assert_eq!(operation_spaces, vec![None, None, None]);
    assert_eq!(constraint_validations(pool, &MEMBER_CHECKS).await?, [true, true, true]);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(the_stored_members_move_into_the_member_columns);
