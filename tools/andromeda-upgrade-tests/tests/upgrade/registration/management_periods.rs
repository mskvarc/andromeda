//! The `management.cooldown` and `management.timeout` a sealed release stored
//! as whole milliseconds carry across as the same numbers, held as the exact
//! decimals this build writes, and a registration that declares no
//! `management` holds neither.

use crate::fixtures::{
    registrations::{StoredPeriods, insert_managed_registration, insert_registration, written_document},
    rehearsal::at,
    statements::read_documents,
    test_error::UpgradeTestError,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The identifier of the registration declaring a `management`.
const MANAGED: &str = "urn:ngsi-ld:ContextSourceRegistration:managed";

/// The identifier of the registration declaring none.
const UNMANAGED: &str = "urn:ngsi-ld:ContextSourceRegistration:unmanaged";

/// The periods the managed registration declares, its timeout past 32 bits.
const PERIODS: StoredPeriods = StoredPeriods {
    cooldown: 500,
    timeout: 4_294_967_296_000,
};

/// The registration `id` as a client writes it, declaring `management` when
/// one is given.
fn registration(id: &str, management: Option<Value>) -> Value {
    let mut registration = json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
        "endpoint": "https://source.example.com/",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-02T00:00:00Z"
    });
    if let Some(management) = management {
        registration["management"] = management;
    }
    registration
}

async fn the_stored_periods_read_back_as_the_same_numbers(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let managed = registration(MANAGED, Some(json!({"cooldown": PERIODS.cooldown, "timeout": PERIODS.timeout})));
    insert_managed_registration(database.pool(), MANAGED, &written_document(&managed)?, PERIODS).await?;
    insert_registration(database.pool(), UNMANAGED, &written_document(&registration(UNMANAGED, None))?).await?;

    database.migrate_to_current().await?;

    let pool = database.pool();
    let cooldowns = read_documents(pool, "context_source_registrations", "management_cooldown_milliseconds", "id", None).await?;
    let timeouts = read_documents(pool, "context_source_registrations", "management_timeout_milliseconds", "id", None).await?;
    assert_eq!(cooldowns, vec![Some(json!(PERIODS.cooldown)), None]);
    assert_eq!(timeouts, vec![Some(json!(PERIODS.timeout)), None]);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release!(the_stored_periods_read_back_as_the_same_numbers);
