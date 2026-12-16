//! How a [`NameCache`] answers a
//! [`NameLookup`](crate::name_lookup::NameLookup): from its memory first, then
//! from the dictionary for what it misses. A read on the pool sees a
//! committed snapshot and publishes what it finds; a read on the caller's
//! connection may see names that caller's transaction interned, so it answers
//! that caller alone.

use crate::{
    committed_read::{committed_rows, committed_schema_epoch},
    dictionary_relation::DictionaryRelation,
    dictionary_rows::{CachePublication, decode, held_publication},
    dictionary_statements::{held_select_query, key_select_query, name_insert_query, name_select_query},
    name_batch::{distinct_text, names_not_yet_held},
    name_cache::NameCache,
    name_lookup::{NameLookup, NameLookupError},
    schema_epoch::{now_millis, read_schema_epoch},
};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use andromeda_telemetry::name_dictionary::record_inserted;
use sqlx::PgConnection;
use std::collections::HashMap;

#[async_trait::async_trait]
impl<N: DictionaryRelation> NameLookup<N> for NameCache<N> {
    /// Resolve names that already exist, without creating any.
    ///
    /// Misses are re-queried on every call rather than remembered, so a name
    /// becomes visible to predicates as soon as it is first written.
    async fn lookup(&self, names: &[N]) -> Result<ResolvedNames<N>, NameLookupError> {
        // The read path resolves on the pool, so it revalidates there too.
        self.revalidate_epoch(committed_schema_epoch(&self.pool)).await?;
        let (mut resolved, missing) = self.probe(names);
        if missing.is_empty() {
            return Ok(ResolvedNames::from_pairs(resolved));
        }
        let wanted = distinct_text(&missing);
        // The pool rather than a caller's connection: publication to the cache
        // is only sound from a committed snapshot, which is what this read sees.
        let rows = committed_rows(&self.pool, &name_select_query::<N>(&wanted)).await?;
        let found = decode::<N>(&rows)?;
        self.absorb(&found, CachePublication::Publish);
        resolved.extend(found);
        Ok(ResolvedNames::from_pairs(resolved))
    }

    /// Resolve names that already exist on the caller's connection, without
    /// creating any.
    ///
    /// The caller's transaction may have interned a name it has not committed,
    /// so what the read finds answers this caller and is not published.
    async fn lookup_on(&self, connection: &mut PgConnection, names: &[N]) -> Result<ResolvedNames<N>, NameLookupError> {
        // On the caller's own connection, never the pool: its transaction
        // already holds a connection.
        self.revalidate_epoch(read_schema_epoch(&mut *connection)).await?;
        let (mut resolved, missing) = self.probe(names);
        if missing.is_empty() {
            return Ok(ResolvedNames::from_pairs(resolved));
        }
        let wanted = distinct_text(&missing);
        let rows = name_select_query::<N>(&wanted).to_query().fetch_all(&mut *connection).await?;
        let found = decode::<N>(&rows)?;
        self.absorb(&found, CachePublication::Withhold);
        resolved.extend(found);
        Ok(ResolvedNames::from_pairs(resolved))
    }

    /// Resolve every name in the caller's transaction, minting the new ones.
    ///
    /// Every statement runs on `connection`, which is the connection the
    /// caller's transaction holds. Two consequences follow, and both are the
    /// point of the method taking it: the dictionary rows commit and roll back
    /// with the write that needed them, and no phase of a commit reaches into
    /// the pool for a second connection while already holding one.
    ///
    /// A cache miss is not evidence that a name is new. The cache only ever
    /// holds what a *committed* read published, and only as much of that as
    /// its budget allows, so every name minted inside a transaction, every name
    /// minted before this process started and every name the cache has since
    /// dropped misses. The dictionary is therefore asked which of the missing
    /// names it already holds, and only the rest are minted.
    async fn resolve_or_create(&self, connection: &mut PgConnection, names: &[N]) -> Result<HashMap<N, N::Key>, NameLookupError> {
        // On the caller's own connection, never the pool: a minting resolution
        // must not hold a second connection while its transaction holds one.
        self.revalidate_epoch(read_schema_epoch(&mut *connection)).await?;
        let (mut resolved, missing) = self.probe(names);
        if missing.is_empty() {
            return Ok(resolved.into_iter().collect());
        }
        let wanted = distinct_text(&missing);

        // The caller's connection rather than the pool: a name an earlier phase
        // of this same transaction minted is uncommitted, and a read that could
        // not see it would count it as new a second time.
        let held_rows = held_select_query::<N>(&wanted).to_query().fetch_all(&mut *connection).await?;
        let held = decode::<N>(&held_rows)?;
        let unheld = names_not_yet_held(&wanted, &held);
        // What the dictionary already held may still be rolled back by the
        // caller's transaction when that transaction wrote it, so by default the
        // mappings answer this caller and go no further (see
        // [`CachePublication`]). The one case that is provably safe is a
        // transaction that has written nothing yet: it holds no transaction id,
        // so every row its snapshot shows was committed by someone else, and
        // publishing those is exactly what lets a write path that resolves its
        // names before its first statement stop asking the dictionary once a
        // name has been committed by any writer.
        self.absorb(&held, held_publication(&held_rows)?);
        resolved.extend(held);
        if unheld.is_empty() {
            return Ok(resolved.into_iter().collect());
        }

        // A name another writer minted since the read above conflicts and
        // inserts nothing, so only this insert's own rows count as minted.
        let inserted = name_insert_query::<N>(&unheld)
            .map_err(NameLookupError::StatementBuild)?
            .to_query()
            .execute(&mut *connection)
            .await?
            .rows_affected();
        record_inserted(N::KIND.into(), inserted);
        let minted = decode::<N>(&name_select_query::<N>(&unheld).to_query().fetch_all(&mut *connection).await?)?;
        self.absorb(&minted, CachePublication::Withhold);
        resolved.extend(minted);
        Ok(resolved.into_iter().collect())
    }

    /// Read keys back as names, answering cached keys without a statement.
    ///
    /// Misses are read on the pool, whose committed snapshot is what makes
    /// publishing them sound, and a key no committed row holds is not
    /// remembered as absent.
    async fn names_of(&self, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError> {
        self.revalidate_epoch(committed_schema_epoch(&self.pool)).await?;
        let (mut named, missing) = self.named_in_memory(keys);
        if missing.is_empty() {
            return Ok(named);
        }
        let rows = committed_rows(&self.pool, &key_select_query::<N>(&missing)).await?;
        let found = decode::<N>(&rows)?;
        self.absorb(&found, CachePublication::Publish);
        named.extend(found.into_iter().map(|(name, key)| (key, name)));
        Ok(named)
    }

    /// Answer from memory alone. A due check of the schema stamp reads it
    /// through the pool, and memory from before a replacement is cleared only
    /// by a resolution, so memory answers neither while a check is due nor
    /// while it holds keys of a replaced schema.
    fn names_held(&self, keys: &[N::Key]) -> Option<HashMap<N::Key, N>> {
        if !self.memory_answers(now_millis()) {
            return None;
        }
        let (named, missing) = self.named_in_memory(keys);
        missing.is_empty().then_some(named)
    }

    /// Read keys back as names on the caller's connection, answering cached
    /// keys without a statement.
    ///
    /// The caller's transaction may have interned a name it has not committed,
    /// so what the read finds answers this caller and is not published.
    async fn names_of_on(&self, connection: &mut PgConnection, keys: &[N::Key]) -> Result<HashMap<N::Key, N>, NameLookupError> {
        self.revalidate_epoch(read_schema_epoch(&mut *connection)).await?;
        let (mut named, missing) = self.named_in_memory(keys);
        if missing.is_empty() {
            return Ok(named);
        }
        let rows = key_select_query::<N>(&missing).to_query().fetch_all(&mut *connection).await?;
        let found = decode::<N>(&rows)?;
        self.absorb(&found, CachePublication::Withhold);
        named.extend(found.into_iter().map(|(name, key)| (key, name)));
        Ok(named)
    }
}
