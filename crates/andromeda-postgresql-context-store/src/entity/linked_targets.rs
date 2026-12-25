//! Listing the entities a query's Relationships name that context sources may be
//! asked for (clauses 4.3.6.7 and 4.5.23.1).

use crate::{
    entity::{repo::EntityRepository, stored_entity_error::StoredEntityError},
    error::ContextStoreError,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::port::linked_target::{LinkedTarget, ListedTargets, TargetListing};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    entity_type_name::EntityTypeName,
    identifier::{Identifier, IdentifierParseError},
    uri::Uri,
};
use andromeda_ngsi_ld_query::{
    entity::compiled::CompiledEntityQuery,
    filter::{listed_holders::ListedHolders, reading::source_held_targets::TargetHolders},
};
use andromeda_postgresql_context_query::linked_targets::build_linked_targets;
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_query::q_predicate::linked_target::{TARGET_ID_COLUMN, TargetPage};
use andromeda_postgresql_schema::current::{CurrentAttributes, EntitySearch};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey};
use indexmap::IndexMap;
use sea_query::Iden;
use sqlx::{Row, postgres::PgRow};
use std::collections::HashMap;

/// How many declarations of targets one statement reads.
const LISTED_ROWS: u32 = 10_000;

/// One target as the rows of a listing name it.
struct ListedTarget {
    /// The keys of its types: those the store holds of it, then those the
    /// Relationships declare.
    types: Vec<EntityTypeNameKey>,
    /// Who holds it.
    holders: TargetHolders,
}

impl EntityRepository {
    /// The page of targets `listing` names, read from the entities `compiled`
    /// selects by what their own state decides; none when the dictionary never
    /// recorded one of the Relationships.
    ///
    /// Rows come in the order of their objects, and one object has a row for
    /// each way it is declared, so the object a full page ends in is left to the
    /// next page, which starts at it.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when a name cannot be resolved through the
    /// dictionaries, when the statement fails, or when a target does not read
    /// back as a URI.
    pub async fn linked_targets(
        &self,
        target: &ContextTarget,
        compiled: &CompiledEntityQuery,
        listing: &TargetListing<'_>,
    ) -> Result<ListedTargets, ContextStoreError> {
        let names = self.resolve_names(compiled).await?;
        let chain: Option<Vec<AttributeNameKey>> = listing
            .chain
            .iter()
            .map(|relationship| names.attributes.get(&AttributeName::from((*relationship).clone())))
            .collect();
        let Some(chain) = chain else {
            return Ok(ListedTargets::default());
        };
        let recorded = self.entity_type_names.lookup(listing.uncovered).await?;
        let keys = |names: &[EntityTypeName]| -> Vec<i32> { names.iter().filter_map(|name| recorded.get(name)).map(EntityTypeNameKey::get).collect() };
        let page = TargetPage {
            holders: listing.holders,
            uncovered: &keys(listing.uncovered),
            unsupplemented: &keys(listing.unsupplemented),
            from: listing.from.map(Uri::as_str),
            at_most: LISTED_ROWS + 1,
        };
        let Some(statement) = build_linked_targets(target, compiled, &chain, page, &names)? else {
            return Ok(ListedTargets::default());
        };
        let rows = self
            .reads
            .acquire_planned(PoolLane::Reads, statement.planning)
            .await?
            .fetch(&statement.select)
            .await?;
        let full = u32::try_from(rows.len()).map_or(true, |read| read > LISTED_ROWS);
        let left: Option<&str> = match rows.last().filter(|_| full) {
            Some(last) => Some(last.try_get(TARGET_ID_COLUMN)?),
            None => None,
        };
        let mut listed: IndexMap<Identifier, ListedTarget> = IndexMap::with_capacity(rows.len());
        for row in &rows {
            let object: &str = row.try_get(TARGET_ID_COLUMN)?;
            let Some(id) = named_entity(object)?.filter(|_| Some(object) != left) else {
                continue;
            };
            let stored = stored_types(row, listing.holders)?;
            let declared: Option<Vec<i32>> = row.try_get(CurrentAttributes::ObjectTypeKeys.to_string().as_str())?;
            let target = listed.entry(id).or_insert_with(|| ListedTarget {
                types: Vec::new(),
                holders: match stored {
                    Some(_) => TargetHolders::StoreAndSources,
                    None => TargetHolders::Sources,
                },
            });
            for key in stored.into_iter().chain(declared).flatten().map(EntityTypeNameKey::from) {
                if !target.types.contains(&key) {
                    target.types.push(key);
                }
            }
        }
        let mut wanted: Vec<EntityTypeNameKey> = listed.values().flat_map(|target| &target.types).copied().collect();
        wanted.sort_unstable_by_key(|key| key.get());
        wanted.dedup();
        let type_names: HashMap<EntityTypeNameKey, EntityTypeName> = self.entity_type_names.names_of(&wanted).await?;
        let targets = listed.into_iter().map(|(id, target)| LinkedTarget {
            id,
            types: target.types.iter().filter_map(|key| type_names.get(key)).cloned().collect(), // clone: several targets are of one type
            holders: target.holders,
        });
        Ok(ListedTargets {
            targets: targets.collect(),
            continues_from: left.map(stored_object).transpose()?,
        })
    }
}

/// The keys of the types the store holds of the target of `row`, `None` for one
/// it does not hold. A listing of the targets only sources hold selects none.
fn stored_types(row: &PgRow, holders: ListedHolders<'_>) -> Result<Option<Vec<i32>>, ContextStoreError> {
    match holders {
        ListedHolders::SourcesAlone => Ok(None),
        ListedHolders::EveryHolder { .. } | ListedHolders::Identified { .. } => Ok(row.try_get(EntitySearch::EntityTypeNameKeys.to_string().as_str())?),
    }
}

/// The URI a stored object is.
///
/// # Errors
///
/// Returns [`ContextStoreError::StoredEntity`] when the stored text is not a
/// URI, a value the broker never wrote.
fn stored_object(object: &str) -> Result<Uri, ContextStoreError> {
    Ok(object.parse::<Uri>().map_err(|error| StoredEntityError::Id(error.into()))?)
}

/// The entity `object` names, `None` for an object longer than an identifier,
/// which names no resource here or at a source.
///
/// # Errors
///
/// Returns [`ContextStoreError::StoredEntity`] when the stored text is not a
/// URI, a value the broker never wrote.
fn named_entity(object: &str) -> Result<Option<Identifier>, ContextStoreError> {
    match object.parse::<Identifier>() {
        Ok(id) => Ok(Some(id)),
        Err(IdentifierParseError::TooLong(_)) => Ok(None),
        Err(malformed @ IdentifierParseError::Malformed(_)) => Err(StoredEntityError::Id(malformed).into()),
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::linked_targets::named_entity;
    use andromeda_ngsi_ld_lexicon::identifier_length::IDENTIFIER_BYTE_LIMIT;

    #[test]
    fn an_object_longer_than_an_identifier_names_no_entity() {
        let named = |object: &str| named_entity(object).expect("a URI").map(|id| id.to_string());
        pretty_assertions::assert_eq!(named("urn:ngsi-ld:Room:1"), Some("urn:ngsi-ld:Room:1".to_owned()));
        pretty_assertions::assert_eq!(named(&format!("urn:ngsi-ld:Room:{}", "r".repeat(IDENTIFIER_BYTE_LIMIT))), None);
        assert!(named_entity("no URI").is_err());
    }
}
