//! An Entity's members beside its attributes, read back from the head a
//! statement selected.
//!
//! Every statement that reads heads selects the members of [`EntityHead`] in
//! the order of [`EntityHead::ALL`], so the head is read by position in that
//! order, its names and types checked once per result.

use crate::{
    column_contract,
    entity::{
        mapper::{stored_entity_key, stored_uri},
        stored_entity_error::StoredEntityError,
        unreadable_entity::UnreadableEntity,
    },
    error::ContextStoreError,
    result_columns::ContractCells,
};
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_ngsi_ld_entity::scopes::Scopes;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, scope::path::ScopePath};
use andromeda_ngsi_ld_model::notification::SysAttrsSnapshot;
use andromeda_postgresql_context_query::entity_head::EntityHead;
use andromeda_postgresql_stored_values::{entity_key::EntityKey, entity_type_name_key::EntityTypeNameKey};
use chrono::{DateTime, Utc};
use std::convert;

column_contract! {
    EntityHead named EntityHead, by convert::identity;
    'r {
        /// The Entity's key, which its rows are read by.
        EntityKey => entity_key: i64,
        /// The Entity's identifier, borrowed from the row.
        Id => id: &'r str,
        /// The Entity's `createdAt` (clause 4.8).
        CreatedAt => created_at: DateTime<Utc>,
        /// The Entity's `modifiedAt` (clause 4.8).
        ModifiedAt => modified_at: DateTime<Utc>,
        /// The number of writes the Entity's row has taken.
        WriteCount => write_count: i64,
        /// The Entity's `expiresAt` (clause 4.22).
        ExpiresAt => expires_at: Option<DateTime<Utc>>,
        /// The Entity's type keys, in written order.
        EntityTypeNameKeys => entity_type_name_keys: Vec<i32>,
        /// The Entity's Scopes as written, `None` when it has none.
        VerbatimScopePaths => verbatim_scope_paths: Option<Vec<String>>,
    }
}

/// An Entity's members beside its attributes, as read.
#[derive(Debug)]
pub struct StoredHead {
    /// The key the Entity's rows are read by.
    pub(crate) key: EntityKey,
    /// The identifier.
    pub(crate) id: Identifier,
    /// The type keys, in written order.
    pub(crate) types: Vec<EntityTypeNameKey>,
    /// The Scopes as written (clause 4.18), `None` when the Entity has none.
    pub(crate) scope: Option<Scopes>,
    /// The clause 4.8 and 4.22 instants.
    pub(crate) sys_attrs: SysAttrsSnapshot,
    /// The version the row stood at when it was read.
    pub(crate) version: EntityVersion,
}

impl StoredHead {
    /// The head `cells` hold, or the Entity it names when a column past its
    /// key and identifier does not read back.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the key or the identifier does not
    /// read back, without which the Entity cannot be named.
    pub(crate) fn of(cells: &ContractCells<'_, EntityHead>) -> Result<Result<StoredHead, UnreadableEntity>, ContextStoreError> {
        let key = stored_entity_key(cells.entity_key()?)?;
        let id = stored_uri(cells.id()?)?;
        Ok(match HeadColumns::of(cells) {
            Ok(columns) => Ok(StoredHead {
                key,
                id,
                types: columns.types,
                scope: columns.scope,
                sys_attrs: columns.sys_attrs,
                version: EntityVersion::new(key.get(), columns.write_count),
            }),
            Err(fault) => Err(UnreadableEntity { id, fault: Box::new(fault) }),
        })
    }
}

/// The columns of a head beside its key and identifier.
struct HeadColumns {
    /// The type keys, in written order.
    types: Vec<EntityTypeNameKey>,
    /// The Scopes as written, `None` when the Entity has none.
    scope: Option<Scopes>,
    /// The clause 4.8 and 4.22 instants.
    sys_attrs: SysAttrsSnapshot,
    /// The number of writes the Entity's row has taken.
    write_count: i64,
}

impl HeadColumns {
    /// The columns `cells` hold beside the key and identifier.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a column does not decode or a Scope
    /// does not read back.
    fn of(cells: &ContractCells<'_, EntityHead>) -> Result<HeadColumns, ContextStoreError> {
        // An entity without a Scope stores NULL rather than an empty list.
        let paths = cells
            .verbatim_scope_paths()?
            .into_iter()
            .flatten()
            .map(|path| path.parse::<ScopePath>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoredEntityError::Scope)?;
        Ok(HeadColumns {
            types: cells.entity_type_name_keys()?.into_iter().map(EntityTypeNameKey::from).collect(),
            scope: Scopes::try_from_paths(paths).ok(),
            sys_attrs: SysAttrsSnapshot {
                created_at: cells.created_at()?,
                modified_at: cells.modified_at()?,
                expires_at: cells.expires_at()?,
            },
            write_count: cells.write_count()?,
        })
    }
}
