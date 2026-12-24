//! Listing the entities a query's Relationships name that the store does not
//! hold (clause 4.5.23.1).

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
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_postgresql_context_query::unheld_targets::build_unheld_targets;
use andromeda_postgresql_pool::pool_share::PoolLane;
use andromeda_postgresql_query::q_predicate::unheld_target::{TARGET_ID_COLUMN, TargetPage};
use andromeda_postgresql_schema::current::CurrentAttributes;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey};
use indexmap::IndexMap;
use sea_query::Iden;
use sqlx::Row;
use std::collections::HashMap;

/// How many declarations of targets one statement reads.
const LISTED_ROWS: u32 = 10_000;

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
    pub async fn unheld_targets(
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
        let uncovered = self.entity_type_names.lookup(listing.uncovered).await?;
        let uncovered: Vec<i32> = listing
            .uncovered
            .iter()
            .filter_map(|name| uncovered.get(name))
            .map(EntityTypeNameKey::get)
            .collect();
        let page = TargetPage {
            uncovered: &uncovered,
            from: listing.from.map(Uri::as_str),
            at_most: LISTED_ROWS + 1,
        };
        let Some(statement) = build_unheld_targets(target, compiled, &chain, page, &names)? else {
            return Ok(ListedTargets::default());
        };
        let rows = self.fetch_on(PoolLane::Reads, &statement).await?;
        let full = u32::try_from(rows.len()).map_or(true, |read| read > LISTED_ROWS);
        let left: Option<&str> = match rows.last().filter(|_| full) {
            Some(last) => Some(last.try_get(TARGET_ID_COLUMN)?),
            None => None,
        };
        let mut declared: IndexMap<Identifier, Vec<EntityTypeNameKey>> = IndexMap::with_capacity(rows.len());
        for row in &rows {
            let object: &str = row.try_get(TARGET_ID_COLUMN)?;
            let Some(id) = named_entity(object)?.filter(|_| Some(object) != left) else {
                continue;
            };
            let types = declared.entry(id).or_default();
            let keys: Vec<i32> = row.try_get(CurrentAttributes::ObjectTypeKeys.to_string().as_str())?;
            for key in keys.into_iter().map(EntityTypeNameKey::from) {
                if !types.contains(&key) {
                    types.push(key);
                }
            }
        }
        let mut wanted: Vec<EntityTypeNameKey> = declared.values().flatten().copied().collect();
        wanted.sort_unstable_by_key(|key| key.get());
        wanted.dedup();
        let type_names: HashMap<EntityTypeNameKey, EntityTypeName> = self.entity_type_names.names_of(&wanted).await?;
        let targets = declared.into_iter().map(|(id, types)| LinkedTarget {
            id,
            object_types: types.iter().filter_map(|key| type_names.get(key)).cloned().collect(), // clone: several targets are declared of one type
        });
        Ok(ListedTargets {
            targets: targets.collect(),
            continues_from: left.map(stored_object).transpose()?,
        })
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
    use crate::entity::unheld_targets::named_entity;
    use andromeda_ngsi_ld_lexicon::identifier_length::IDENTIFIER_BYTE_LIMIT;

    #[test]
    fn an_object_longer_than_an_identifier_names_no_entity() {
        let named = |object: &str| named_entity(object).expect("a URI").map(|id| id.to_string());
        pretty_assertions::assert_eq!(named("urn:ngsi-ld:Room:1"), Some("urn:ngsi-ld:Room:1".to_owned()));
        pretty_assertions::assert_eq!(named(&format!("urn:ngsi-ld:Room:{}", "r".repeat(IDENTIFIER_BYTE_LIMIT))), None);
        assert!(named_entity("no URI").is_err());
    }
}
