//! Reaching the dictionaries for the keys a write flattens with and the names
//! a read assembles with.
//!
//! A write mints the key of every name [`MentionedNames`] collects inside its
//! own transaction, on the connection that transaction holds: a key a stored
//! row references is written by the same transaction as the row, so it exists
//! exactly when the row does and vanishes with it on rollback. A read looks up
//! the names behind every key [`HeldKeys`] collects once per dictionary, on
//! the dictionaries' own pool, before it assembles; a read whose rows still
//! arrive on a connection of that pool asks the dictionaries' memory first and
//! reaches the pool only after it has let that connection go.

use crate::name_keys::{HeldKeys, KeyNames, MentionedNames, NameKeys};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, reference::NgsiLdReference};
use andromeda_postgresql_name_dictionary::name_lookup::{NameLookup, NameLookupError};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
use sqlx::PgConnection;
use std::collections::HashMap;

/// Mint the dictionary key of every name `mentioned` collects, in
/// `connection`'s transaction, one resolution per dictionary, each name asked
/// for once.
///
/// # Errors
///
/// Returns [`NameLookupError`] when a dictionary cannot be resolved.
pub async fn resolve_mentioned(
    connection: &mut PgConnection,
    mentioned: MentionedNames,
    entity_type_names: &dyn NameLookup<EntityTypeName>,
    attribute_names: &dyn NameLookup<AttributeName>,
) -> Result<NameKeys, NameLookupError> {
    let MentionedNames { attributes, types } = distinct(mentioned);
    let types = if types.is_empty() {
        HashMap::new()
    } else {
        entity_type_names.resolve_or_create(&mut *connection, &types).await?
    };
    let attributes = if attributes.is_empty() {
        HashMap::new()
    } else {
        attribute_names.resolve_or_create(connection, &attributes).await?
    };
    Ok(NameKeys::new(ResolvedNames::from_pairs(attributes), ResolvedNames::from_pairs(types)))
}

/// The names `mentioned` collects, each once, in sorted order.
#[must_use]
pub fn distinct(mentioned: MentionedNames) -> MentionedNames {
    let MentionedNames { mut attributes, mut types } = mentioned;
    types.sort_unstable();
    types.dedup();
    attributes.sort_unstable();
    attributes.dedup();
    MentionedNames { attributes, types }
}

/// The names behind `held`, one lookup per dictionary.
///
/// # Errors
///
/// Returns [`NameLookupError`] when a dictionary cannot be read.
pub async fn names_of(
    held: &HeldKeys,
    attribute_names: &dyn NameLookup<AttributeName>,
    entity_type_names: &dyn NameLookup<EntityTypeName>,
) -> Result<KeyNames, NameLookupError> {
    let attributes = attribute_names.names_of(&held.attributes).await?;
    let types = entity_type_names.names_of(&held.types).await?;
    Ok(key_names(attributes, &types))
}

/// The names behind `held` for a read that holds a connection of the
/// dictionaries' pool while it asks: what the dictionaries hold in memory
/// when they hold every one, otherwise one lookup per dictionary through the
/// pool once `release` has ended the read and handed its connection back. The
/// read never waits for a second connection of the pool while it holds one.
///
/// # Errors
///
/// Returns the failure of `release`, or [`NameLookupError`] when a dictionary
/// cannot be read.
pub async fn names_releasing<E: From<R> + From<NameLookupError>, R>(
    held: &HeldKeys,
    attribute_names: &dyn NameLookup<AttributeName>,
    entity_type_names: &dyn NameLookup<EntityTypeName>,
    release: impl Future<Output = Result<(), R>>,
) -> Result<KeyNames, E> {
    let in_memory = attribute_names.names_held(&held.attributes).zip(entity_type_names.names_held(&held.types));
    if let Some((attributes, types)) = in_memory {
        return Ok(key_names(attributes, &types));
    }
    release.await?;
    Ok(names_of(held, attribute_names, entity_type_names).await?)
}

/// The names of one read, its type IRIs as the references assembly reads.
fn key_names(attributes: HashMap<AttributeNameKey, AttributeName>, types: &HashMap<EntityTypeNameKey, EntityTypeName>) -> KeyNames {
    KeyNames::from_pairs(attributes, types.iter().map(|(key, name)| (*key, NgsiLdReference::from(name))))
}

#[cfg(test)]
mod tests {
    use crate::{
        name_keys::{HeldKeys, MentionedNames},
        name_resolution::{distinct, names_releasing},
    };
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, reference::NgsiLdReference};
    use andromeda_postgresql_name_dictionary::name_lookup::{NameLookup, NameLookupError};
    use andromeda_postgresql_stored_values::{
        attribute_name_key::AttributeNameKey,
        entity_type_name_key::EntityTypeNameKey,
        interned_name::InternedName,
        resolved_names::ResolvedNames,
    };
    use sqlx::PgConnection;
    use std::{
        collections::HashMap,
        fmt::Debug,
        str::FromStr,
        sync::{Arc, Mutex},
    };
    use tokio::task::yield_now;

    /// What a read did, in the order it did it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Step {
        /// The read ended and handed its connection back.
        Released,
        /// A dictionary was read through its pool.
        ReadThroughPool,
    }

    /// The steps of one read, shared by its dictionaries and its release.
    type Steps = Arc<Mutex<Vec<Step>>>;

    /// A dictionary double whose memory holds `held`, and whose pool names
    /// every key `https://ex.org/n<key>`.
    #[derive(Debug)]
    struct Dictionary<N: InternedName> {
        /// What memory answers, every key asked or none.
        held: Option<HashMap<N::Key, N>>,
        /// The steps of the read the dictionary serves.
        steps: Steps,
    }

    #[async_trait::async_trait]
    impl<N: InternedName> NameLookup<N> for Dictionary<N>
    where
        <N as FromStr>::Err: Debug,
    {
        async fn lookup(&self, _names: &[N]) -> Result<ResolvedNames<N>, NameLookupError> {
            Ok(ResolvedNames::default())
        }

        async fn lookup_on(&self, _connection: &mut PgConnection, names: &[N]) -> Result<ResolvedNames<N>, NameLookupError> {
            self.lookup(names).await
        }

        async fn resolve_or_create(&self, _connection: &mut PgConnection, _names: &[N]) -> Result<HashMap<N, N::Key>, NameLookupError> {
            Ok(HashMap::new())
        }

        async fn names_of(&self, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError> {
            self.steps.lock().expect("the steps are not poisoned").push(Step::ReadThroughPool);
            Ok(keys
                .iter()
                .map(|key| (*key, format!("https://ex.org/n{}", N::key_value(*key)).parse().expect("a name")))
                .collect())
        }

        async fn names_of_on(&self, _connection: &mut PgConnection, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError> {
            self.names_of(keys).await
        }

        fn names_held(&self, _keys: &[N::Key]) -> Option<HashMap<N::Key, N>> {
            self.held.clone()
        }
    }

    /// The keys of a read holding attribute 3 and type 5.
    fn held() -> HeldKeys {
        HeldKeys {
            attributes: vec![AttributeNameKey::from(3)],
            types: vec![EntityTypeNameKey::from(5)],
        }
    }

    /// The dictionaries of one read, each holding in memory what it is given.
    fn dictionaries(
        attributes: Option<HashMap<AttributeNameKey, AttributeName>>,
        types: Option<HashMap<EntityTypeNameKey, EntityTypeName>>,
    ) -> (Dictionary<AttributeName>, Dictionary<EntityTypeName>, Steps) {
        let steps = Steps::default();
        let attribute_names = Dictionary {
            held: attributes,
            steps: Arc::clone(&steps),
        };
        let entity_type_names = Dictionary {
            held: types,
            steps: Arc::clone(&steps),
        };
        (attribute_names, entity_type_names, steps)
    }

    /// The release of a read, which gives way once as reading out the rest of
    /// a page does, recording that it ran.
    async fn release(steps: &Steps) -> Result<(), NameLookupError> {
        yield_now().await;
        steps.lock().expect("the steps are not poisoned").push(Step::Released);
        Ok(())
    }

    #[tokio::test]
    async fn names_the_dictionaries_hold_in_memory_answer_without_releasing_the_read() {
        let speed: AttributeName = "https://ex.org/speed".parse().expect("a name");
        let vehicle: EntityTypeName = "https://ex.org/Vehicle".parse().expect("a name");
        let (attribute_names, entity_type_names, steps) = dictionaries(
            Some([(AttributeNameKey::from(3), speed.clone())].into_iter().collect()),
            Some([(EntityTypeNameKey::from(5), vehicle.clone())].into_iter().collect()),
        );
        let names = names_releasing::<NameLookupError, _>(&held(), &attribute_names, &entity_type_names, release(&steps))
            .await
            .expect("memory answers");
        pretty_assertions::assert_eq!(names.attribute(AttributeNameKey::from(3)), Some(&speed));
        pretty_assertions::assert_eq!(names.type_name(EntityTypeNameKey::from(5)).map(NgsiLdReference::as_str), Some(vehicle.as_str()));
        pretty_assertions::assert_eq!(*steps.lock().expect("the steps are not poisoned"), Vec::<Step>::new());
    }

    /// One dictionary missing a key sends both through the pool, and only
    /// after the read has let its connection go.
    #[tokio::test]
    async fn a_name_memory_lacks_is_read_through_the_pool_after_the_read_is_released() {
        let speed: AttributeName = "https://ex.org/speed".parse().expect("a name");
        let (attribute_names, entity_type_names, steps) = dictionaries(Some([(AttributeNameKey::from(3), speed)].into_iter().collect()), None);
        let names = names_releasing::<NameLookupError, _>(&held(), &attribute_names, &entity_type_names, release(&steps))
            .await
            .expect("the pool answers");
        pretty_assertions::assert_eq!(names.attribute(AttributeNameKey::from(3)).map(InternedName::as_str), Some("https://ex.org/n3"));
        pretty_assertions::assert_eq!(
            names.type_name(EntityTypeNameKey::from(5)).map(NgsiLdReference::as_str),
            Some("https://ex.org/n5")
        );
        pretty_assertions::assert_eq!(
            *steps.lock().expect("the steps are not poisoned"),
            vec![Step::Released, Step::ReadThroughPool, Step::ReadThroughPool]
        );
    }

    #[tokio::test]
    async fn a_release_that_fails_fails_the_read_before_any_dictionary_is_read() {
        let (attribute_names, entity_type_names, steps) = dictionaries(None, None);
        let failed = names_releasing::<NameLookupError, _>(&held(), &attribute_names, &entity_type_names, async { Err(NameLookupError::Saturated) }).await;
        assert!(matches!(failed, Err(NameLookupError::Saturated)), "{failed:?}");
        pretty_assertions::assert_eq!(*steps.lock().expect("the steps are not poisoned"), Vec::<Step>::new());
    }

    #[test]
    fn every_mentioned_name_is_asked_for_once_in_sorted_order() {
        let attribute = |raw: &str| raw.parse().expect("an attribute name");
        let entity_type = |raw: &str| raw.parse().expect("an entity type name");
        let mentioned = MentionedNames {
            attributes: vec![attribute("https://ex.org/b"), attribute("https://ex.org/a"), attribute("https://ex.org/b")],
            types: vec![entity_type("https://ex.org/T"), entity_type("https://ex.org/T")],
        };
        let MentionedNames { attributes, types } = distinct(mentioned);
        pretty_assertions::assert_eq!(attributes, vec![attribute("https://ex.org/a"), attribute("https://ex.org/b")]);
        pretty_assertions::assert_eq!(types, vec![entity_type("https://ex.org/T")]);
    }
}
