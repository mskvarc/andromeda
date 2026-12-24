//! The failures a rehearsal test propagates instead of unwrapping.

use andromeda_configuration::schema::db_name_prefix::DbNamePrefixError;
use andromeda_context_space::snapshot_key::SnapshotKeyError;
use andromeda_http_headers::via::ViaParseError;
use andromeda_json_literal::admission::JsonLiteralError;
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_geometry::geojson::GeometryError;
use andromeda_ngsi_ld_lexicon::{context_source_pseudonym::ContextSourcePseudonymError, identifier::IdentifierParseError, tenant::InvalidTenantName};
use andromeda_ngsi_ld_query::{filter::filter_error::FilterError, term_expander::TermExpansionError};
use andromeda_notification::{delivery_backoff::DeliveryBackoffError, delivery_lease::LeaseTermError, error::NotificationError};
use andromeda_postgresql_attribute_instance::stored_members::StoredInstanceError;
use andromeda_postgresql_context_store::error::ContextStoreError;
use andromeda_postgresql_encoding::ewkb::EwkbError;
use andromeda_postgresql_name_dictionary::name_lookup::NameLookupError;
use andromeda_postgresql_stored_values::value_kind::ValueKind;
use andromeda_postgresql_temporal_store::error::TemporalStoreError;
use andromeda_snapshot::error::SnapshotError;
use andromeda_subscription::error::SubscriptionError;
use andromeda_subscription_forwarding::error::SubscriptionForwardingError;
use andromeda_tenancy::error::TenancyError;
use andromeda_upgrade_tests::upgrade_database_error::{UpgradeDatabaseError, UpgradeServerError};
use sea_query::error::Error as StatementError;
use sqlx::migrate::MigrateError;
use thiserror::Error;

/// Why a rehearsal test could not run to its assertions.
#[derive(Debug, Error)]
pub(crate) enum UpgradeTestError {
    /// The database could not be created, migrated or dropped.
    #[error(transparent)]
    Database(#[from] UpgradeDatabaseError),
    /// The server is not named.
    #[error(transparent)]
    Server(#[from] UpgradeServerError),
    /// A statement failed on the server.
    #[error("a statement failed")]
    Query(#[from] sqlx::Error),
    /// A statement could not be assembled.
    #[error("a statement could not be assembled")]
    Statement(#[from] StatementError),
    /// A migration ledger could not be read.
    #[error("a migration ledger could not be read")]
    Ledger(#[from] MigrateError),
    /// A Snapshot key the database issued is not one.
    #[error("a snapshot key could not be read")]
    SnapshotKey(#[from] SnapshotKeyError),
    /// A Snapshot URI the test names is not one.
    #[error("a snapshot URI could not be read")]
    Identifier(#[from] IdentifierParseError),
    /// A context source pseudonym the test names is not one.
    #[error("a context source pseudonym could not be read")]
    Pseudonym(#[from] ContextSourcePseudonymError),
    /// A hop of a `Via` chain the test names is not one.
    #[error("a hop of a `Via` chain could not be read")]
    Via(#[from] ViaParseError),
    /// The broker's Snapshot store refused a step.
    #[error("the snapshot store failed")]
    Snapshot(#[from] SnapshotError),
    /// The broker's decoder refused an element the upgrade left.
    #[error("the broker cannot read a stored sub-attribute")]
    Stored(#[from] StoredInstanceError),
    /// The broker's tenant registry could not be opened.
    #[error("the tenant registry could not be opened")]
    Registry(#[from] ContextStoreError),
    /// The broker's obligation read failed.
    #[error("the obligation read failed")]
    Obligation(#[source] ContextStoreError),
    /// The broker's redirect ledger refused a step.
    #[error("the redirect ledger failed")]
    Forwarding(#[from] SubscriptionForwardingError),
    /// The broker's Subscription store cannot read a stored Subscription.
    #[error("the subscription store failed")]
    Subscription(#[from] SubscriptionError),
    /// A URL the test names is not one.
    #[error("a URL could not be read")]
    Url(#[from] url::ParseError),
    /// The broker's tenant registry refused a step.
    #[error("the tenant registry failed")]
    Tenancy(#[from] TenancyError),
    /// The broker's name dictionary could not read a stored name.
    #[error("the name dictionary could not be read")]
    NameLookup(#[from] NameLookupError),
    /// A tenant name the test names is not one.
    #[error("a tenant name could not be read")]
    TenantName(#[from] InvalidTenantName),
    /// A database name prefix the test builds is not one.
    #[error("a database name prefix could not be read")]
    Prefix(#[from] DbNamePrefixError),
    /// A document the test builds or reads is not the JSON it expects.
    #[error("a document could not be read or written")]
    Json(#[from] sonic_rs::Error),
    /// The broker cannot write the Context Source Property document of a
    /// registration the test builds.
    #[error("a context source property document could not be written")]
    PropertyDocument(#[from] JsonLiteralError),
    /// A stored filter is no `q` this build reads.
    #[error("a stored filter could not be read")]
    Filter(#[from] FilterError),
    /// A stored filter names a name that is no absolute IRI.
    #[error("a stored filter names no absolute IRI")]
    TermExpansion(#[from] TermExpansionError),
    /// The broker's temporal store refused a step.
    #[error("the temporal store failed")]
    Temporal(#[from] TemporalStoreError),
    /// The broker's delivery queue refused a round.
    #[error("the delivery queue failed")]
    Notification(#[from] NotificationError),
    /// A lease term the test names is not one.
    #[error("a lease term could not be built")]
    LeaseTerm(#[from] LeaseTermError),
    /// A retry schedule the test names is not one a delivery is retried on.
    #[error("a retry schedule could not be built")]
    Backoff(#[from] DeliveryBackoffError),
    /// A geometry the upgrade stored is no EWKB the broker decodes.
    #[error("a stored geometry could not be decoded")]
    Ewkb(#[from] EwkbError),
    /// A geometry text the test writes is no geometry the broker reads.
    #[error("a geometry text could not be read")]
    GeometryText(#[from] GeometryError),
    /// The members stored beside a geometry are not members the broker reads.
    #[error("the members stored beside a geometry could not be read")]
    GeometryMembers(#[from] EntityRefusal),
    /// A value the upgrade converts holds another kind than a geometry.
    #[error("a converted value holds the {} kind, not a geometry", .kind.label())]
    NotAGeometry {
        /// The kind the value holds.
        kind: ValueKind,
    },
    /// A row the test needs is missing.
    #[error("the row for {what} is missing")]
    Missing {
        /// What the test looked for.
        what: &'static str,
    },
    /// A session still holds the tenant template the test drops.
    #[error("a session still holds the tenant template")]
    TemplateHeld,
}
