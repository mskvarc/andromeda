//! In-process cache over one name dictionary.
//!
//! `attribute_names` maps expanded attribute IRIs to the `INTEGER` key used by
//! the temporal catalogue, the history hypertable, and the
//! `current_attributes` rows; `entity_type_names` maps expanded
//! type IRIs to the key the `entity_type_name_keys` arrays carry. Both the write path
//! (which must create missing entries) and the read path (which must not)
//! resolve through this one cache, so a tenant holds a single copy of each
//! dictionary rather than one per repository. The cache is generic over the
//! [`DictionaryRelation`] so the two dictionaries share one implementation
//! and one set of statements.

use crate::{
    bounded_keys::{bounded_keys, bounded_names, preload_row_limit},
    dictionary_relation::DictionaryRelation,
    dictionary_rows::{CachePublication, decode},
    dictionary_statements::preload_query,
    name_lookup::NameLookupError,
    schema_epoch::SchemaEpoch,
};
use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_telemetry::name_dictionary::{DictionaryEntries, record_lookups};
use moka::sync::Cache;
use sqlx::postgres::PgPool;
use std::{
    collections::HashMap,
    fmt::Debug,
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// The dictionary reads behind each lookup the cache cannot answer from memory.
mod lookup;

/// Cache of expanded IRI to dictionary key, and back, for one dictionary.
///
/// The cache is bounded by the byte budget and idle timeout of its
/// [`NameCacheConfig`]; the dictionary behind it is not. A name the cache has
/// dropped is a miss like any other and is read back from the table, so the
/// budget bounds this process's memory without ever refusing a name.
///
/// Only *committed hits* are ever stored. A miss is deliberately not memoised:
/// the read path resolves per query execution, and caching "this name does not
/// exist" would make a name created after the first lookup permanently
/// invisible to predicates, which compile an unknown IRI to a constant
/// `FALSE`. A mapping minted inside a caller's transaction is likewise not
/// stored (see [`CachePublication`]); it is published by the first read that
/// provably sees a committed snapshot, which is either a pool-side lookup or a
/// minting resolution made by a transaction that has not written yet.
///
/// The memory is held by handle: a cache made [`NameCache::through`] another
/// pool answers from, fills and invalidates the same memory, and only the
/// reads it makes of the dictionary go to its own pool.
#[derive(Debug)]
pub struct NameCache<N: DictionaryRelation> {
    /// The tenant database pool, used only by reads that need a committed
    /// snapshot. Minting runs on the caller's own connection.
    pool: PgPool,
    /// Cached mappings from expanded IRI text to dictionary key, bounded by
    /// the configured byte budget and idle timeout; every cache made through
    /// another pool holds the same map.
    keys: Cache<N, N::Key>,
    /// The same committed mappings from key to name, bounded the same way,
    /// filled at the same points and held the same way.
    names: Cache<N::Key, N>,
    /// How many rows a preload reads at most, derived from the byte budget.
    preload_rows: u64,
    /// The tenant's schema generation, shared by every dictionary of the
    /// tenant, so one read of the stamp serves them all. A fresh migration
    /// re-stamps the schema, so the stamp advances whenever the schema was
    /// dropped and recreated, whether by dropping the database or the schema,
    /// which is exactly when every cached key goes stale. See
    /// [`NameCache::revalidate_epoch`].
    epoch: Arc<SchemaEpoch>,
    /// The count of replaced generations, as [`SchemaEpoch`] reports it, that
    /// the memory was last cleared for: it holds no key of a generation before
    /// that one. One count for the memory, whichever pool resolved.
    cleared_for: Arc<AtomicU64>,
    /// This cache's share of the dictionary's entries gauge, taken back out
    /// when the last handle on the memory is dropped with its tenant.
    entries: Arc<DictionaryEntries>,
}

impl<N: DictionaryRelation> NameCache<N> {
    /// Create a cache backed by the given tenant pool, holding as much of the
    /// dictionary as `config` budgets for, and checked against the tenant's
    /// schema generation `epoch`.
    #[must_use]
    pub fn new(pool: &PgPool, config: &NameCacheConfig, epoch: &Arc<SchemaEpoch>) -> NameCache<N> {
        NameCache {
            pool: pool.clone(),
            keys: bounded_keys(config),
            names: bounded_names(config),
            preload_rows: preload_row_limit(config),
            epoch: Arc::clone(epoch),
            cleared_for: Arc::new(AtomicU64::new(epoch.replaced())),
            entries: Arc::new(DictionaryEntries::new(N::KIND.into())),
        }
    }

    /// This cache, reading what it misses, its preload and its schema-stamp
    /// probes through `pool` instead.
    ///
    /// Both answer from one memory: a name either publishes is a hit for the
    /// other, and a generation either finds replaced clears it for both. Both
    /// are checked against the same tenant schema generation. `pool` reaches
    /// the same tenant database, through its own connections.
    #[must_use]
    pub fn through(&self, pool: &PgPool) -> NameCache<N> {
        NameCache {
            pool: pool.clone(),
            keys: self.keys.clone(),
            names: self.names.clone(),
            preload_rows: self.preload_rows,
            epoch: Arc::clone(&self.epoch),
            cleared_for: Arc::clone(&self.cleared_for),
            entries: Arc::clone(&self.entries),
        }
    }

    /// Load as much of the dictionary as the budget holds into the cache,
    /// oldest names first.
    ///
    /// Removes the cold-miss round trip otherwise paid on first use of each
    /// IRI, on both the write and the read path. A dictionary larger than the
    /// budget is read only up to what could fit; the rest is resolved from the
    /// table on first use, as any miss is.
    ///
    /// # Errors
    ///
    /// Returns [`NameLookupError::Statement`] when the read fails and one of
    /// the `Stored*` variants when a stored row is unreadable.
    pub async fn preload(&self) -> Result<(), NameLookupError> {
        let rows = preload_query::<N>(self.preload_rows).to_query().fetch_all(&self.pool).await?;
        self.absorb(&decode::<N>(&rows)?, CachePublication::Publish);
        Ok(())
    }

    /// How many names the cache holds right now.
    ///
    /// The cache applies writes lazily and its count lags them until pending
    /// maintenance runs, so the count is read after running it. Only a write
    /// pays for that, so the entries gauge follows writes and an eviction shows
    /// in it at the next one.
    fn held_entries(&self) -> u64 {
        self.keys.run_pending_tasks();
        self.keys.entry_count()
    }

    /// Answer from the cache what it can, and report what it cannot.
    ///
    /// Every consult counts each name asked as a hit or a miss. It reports no
    /// entry count: reading one runs the cache's pending maintenance, which a
    /// lookup must not pay for.
    fn probe<'a>(&self, names: &'a [N]) -> (Vec<(N, N::Key)>, Vec<&'a N>) {
        let mut resolved = Vec::with_capacity(names.len());
        let mut missing = Vec::new();
        for name in names {
            match self.keys.get(name) {
                Some(id) => resolved.push((name.clone(), id)),
                None => missing.push(name),
            }
        }
        record_lookups(N::KIND.into(), resolved.len(), missing.len());
        (resolved, missing)
    }

    /// The names the cache holds for `keys`, and the distinct values of the
    /// keys it does not, sorted.
    fn named_in_memory(&self, keys: &[N::Key]) -> (HashMap<N::Key, N>, Vec<i32>) {
        let mut named = HashMap::with_capacity(keys.len());
        let mut missing = Vec::new();
        for key in keys {
            match self.names.get(key) {
                Some(name) => {
                    named.insert(*key, name);
                }
                None => missing.push(N::key_value(*key)),
            }
        }
        missing.sort_unstable();
        missing.dedup();
        (named, missing)
    }

    /// Record what one read resolved, publishing it only when the read saw a
    /// committed snapshot.
    fn absorb(&self, resolved: &[(N, N::Key)], publication: CachePublication) {
        match publication {
            CachePublication::Publish => {
                for (name, id) in resolved {
                    self.keys.insert(name.clone(), *id);
                    self.names.insert(*id, name.clone());
                }
                self.entries.report(self.held_entries());
            }
            CachePublication::Withhold => {}
        }
    }

    /// Clear the memory when the tenant schema was replaced since it was last
    /// cleared, re-reading the schema stamp through `stamp` first when the
    /// tenant's check is due.
    ///
    /// A tenant database dropped and recreated under the same name comes back
    /// with fresh `IDENTITY` sequences, so every name->key mapping this cache
    /// published against the previous generation now points at a dictionary row
    /// that does not exist, and a write that trusts one raises
    /// `fk_temporal_attribute_streams_attribute_name`. The broker performs
    /// no such drop itself and nothing evicts a runtime whose registry row still
    /// stands, so only operator surgery opens this window; the check closes it
    /// by clearing the cache once the schema stamp the tenant was warmed against
    /// changes.
    ///
    /// The tenant's [`SchemaEpoch`] reads the stamp at most once per check
    /// interval for all of its dictionaries, so a resolution that touches
    /// nothing but cached hits pays at most that one catalogue read, and a
    /// dictionary learns of a replacement another dictionary's read found with
    /// no read of its own.
    async fn revalidate_epoch(&self, stamp: impl Future<Output = Result<Option<i64>, sqlx::Error>>) -> Result<(), NameLookupError> {
        let replaced = self.epoch.replacements(stamp).await?;
        if self.cleared_for.fetch_max(replaced, Ordering::Relaxed) < replaced {
            self.keys.invalidate_all();
            self.names.invalidate_all();
        }
        Ok(())
    }

    /// Whether memory alone may answer at `now`, a reading of the schema
    /// check's millisecond clock: the tenant's check of the schema stamp is
    /// not due, and the memory was cleared for every replacement the last
    /// check found.
    fn memory_answers(&self, now: u64) -> bool {
        !self.epoch.check_due(now) && self.cleared_for.load(Ordering::Relaxed) >= self.epoch.replaced()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        committed_read::committed_schema_epoch,
        dictionary_relation::DictionaryRelation,
        dictionary_rows::CachePublication,
        dictionary_statements::{SNAPSHOT_IS_COMMITTED_COLUMN, held_select_query, key_select_query, name_insert_query, name_select_query, preload_query},
        name_batch::{distinct_text, names_not_yet_held},
        name_cache::NameCache,
        name_lookup::NameLookup,
        schema_epoch::{
            SchemaEpoch,
            tests::{counted_stamp, due_epoch},
        },
    };
    use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
    use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, interned_name::InternedName};
    use andromeda_telemetry::{
        names::{NAME_DICTIONARY_ENTRIES, NAME_DICTIONARY_LOOKUPS_TOTAL},
        recorder::TelemetryRecorder,
    };
    use sea_query::PostgresQueryBuilder;
    use sqlx::postgres::{PgConnectOptions, PgPool};
    use std::{
        collections::HashMap,
        error::Error,
        slice,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    /// A cache over a pool that can never connect.
    ///
    /// Every test below asserts that some path issues no statement, and an
    /// unroutable host is what turns a violation into a failure instead of a
    /// silent round trip to whatever database the environment points at.
    /// `connect_lazy_with` does not dial on construction, so building it is
    /// infallible.
    fn cache<N: DictionaryRelation>() -> NameCache<N> {
        cache_of(&Arc::new(SchemaEpoch::new()))
    }

    /// A cache over a pool that can never connect, checked against `epoch`.
    fn cache_of<N: DictionaryRelation>(epoch: &Arc<SchemaEpoch>) -> NameCache<N> {
        NameCache::new(
            &PgPool::connect_lazy_with(PgConnectOptions::new().host("invalid.invalid").port(1)),
            &NameCacheConfig::default(),
            epoch,
        )
    }

    /// The two dictionaries of one tenant, each holding one published name,
    /// checked against one schema generation warmed against stamp 1 whose
    /// check is due.
    fn filled_tenant() -> Result<(NameCache<AttributeName>, NameCache<EntityTypeName>), Box<dyn Error>> {
        let epoch = due_epoch(Some(1));
        let (attributes, types) = (cache_of::<AttributeName>(&epoch), cache_of::<EntityTypeName>(&epoch));
        attributes.absorb(
            &[("https://example.com/speed".parse::<AttributeName>()?, AttributeNameKey::from(7))],
            CachePublication::Publish,
        );
        types.absorb(
            &[("https://example.com/Vehicle".parse::<EntityTypeName>()?, EntityTypeNameKey::from(3))],
            CachePublication::Publish,
        );
        Ok((attributes, types))
    }

    /// The behaviour every dictionary shares, stated once and instantiated per
    /// name type: the two dictionaries differ in their relation and their key
    /// type and in nothing else.
    macro_rules! name_cache_tests {
        ($module:ident, $name:ty, $key:ty, $first:literal, $second:literal, $table:literal) => {
            mod $module {
                use crate::name_cache::tests::*;
                use pretty_assertions::assert_eq;

                /// The one interned name these tests resolve.
                fn first() -> $name {
                    $first.parse().expect("valid name")
                }

                /// A second interned name, ordered before the first.
                fn second() -> $name {
                    $second.parse().expect("valid name")
                }

                #[tokio::test]
                async fn lookup_of_no_names_does_not_touch_the_database() {
                    let resolved = cache::<$name>().lookup(&[]).await;
                    assert!(
                        resolved.is_ok_and(|names| names.is_empty()),
                        "an empty lookup must resolve to nothing without a query"
                    );
                }

                #[tokio::test]
                async fn lookup_serves_cached_hits_without_a_query() {
                    let cache = cache::<$name>();
                    cache.keys.insert(first(), <$key>::from(7));
                    // The pool points nowhere, so this only succeeds if no query is issued.
                    let resolved = cache.lookup(&[first()]).await.ok().and_then(|names| names.get(&first()));
                    assert_eq!(resolved, Some(<$key>::from(7)));
                }

                /// A resolution with nothing left to find issues no statement at all,
                /// which is what lets a fully cached batch mint names without a round
                /// trip. The empty request is the degenerate case of the same rule.
                #[tokio::test]
                async fn a_request_whose_names_are_all_cached_leaves_nothing_to_mint() {
                    let cache = cache::<$name>();
                    cache.keys.insert(first(), <$key>::from(7));
                    let asked = [first()];
                    let (resolved, missing) = cache.probe(&asked);
                    assert_eq!(resolved, vec![(first(), <$key>::from(7))]);
                    assert!(missing.is_empty(), "a cached name is never asked of the dictionary again");
                    let (empty, nothing) = cache.probe(&[]);
                    assert!(empty.is_empty() && nothing.is_empty(), "an empty request resolves to nothing");
                }

                #[tokio::test]
                async fn a_miss_is_never_written_back_to_the_cache() {
                    // Guards the invariant that makes execution-time resolution safe: if
                    // a miss were memoised, a name created after the first lookup would
                    // stay invisible to predicates for the lifetime of the process.
                    let cache = cache::<$name>();
                    let asked = ["https://example.com/never-written".parse::<$name>().expect("valid name")];
                    let (resolved, missing) = cache.probe(&asked);
                    assert!(resolved.is_empty());
                    assert_eq!(missing.len(), 1);
                    assert!(!cache.keys.contains_key(&asked[0]), "a failed lookup must not populate the cache");
                }

                #[tokio::test]
                async fn names_of_no_keys_does_not_touch_the_database() {
                    let named = cache::<$name>().names_of(&[]).await;
                    assert!(
                        named.is_ok_and(|names| names.is_empty()),
                        "an empty read must answer nothing without a query"
                    );
                }

                #[tokio::test]
                async fn names_of_cached_keys_are_served_without_a_query() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7))], CachePublication::Publish);
                    // The pool points nowhere, so this only succeeds if no query is issued.
                    let named = cache.names_of(&[<$key>::from(7), <$key>::from(7)]).await.ok();
                    assert_eq!(named.and_then(|names| names.get(&<$key>::from(7)).cloned()), Some(first()));
                }

                #[tokio::test]
                async fn the_names_held_in_memory_answer_every_key_without_a_statement() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7)), (second(), <$key>::from(9))], CachePublication::Publish);
                    let held = cache.names_held(&[<$key>::from(9), <$key>::from(7), <$key>::from(9)]);
                    assert_eq!(
                        held,
                        Some([(<$key>::from(7), first()), (<$key>::from(9), second())].into_iter().collect())
                    );
                    assert_eq!(cache.names_held(&[]), Some(HashMap::new()));
                }

                /// One key the memory lacks leaves the whole answer to the
                /// dictionary, which the caller reads once it holds no
                /// connection of the pool.
                #[tokio::test]
                async fn memory_lacking_one_key_answers_none_of_them() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7))], CachePublication::Publish);
                    assert_eq!(cache.names_held(&[<$key>::from(7), <$key>::from(8)]), None);
                    cache.absorb(&[(second(), <$key>::from(9))], CachePublication::Withhold);
                    assert_eq!(cache.names_held(&[<$key>::from(9)]), None, "a withheld mapping is not held");
                }

                /// A mapping minted inside a transaction answers neither
                /// direction for anyone but its caller.
                #[tokio::test]
                async fn a_withheld_resolution_names_no_key() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7))], CachePublication::Withhold);
                    assert!(!cache.names.contains_key(&<$key>::from(7)));
                }

                #[test]
                fn a_batch_of_keys_is_read_back_through_a_single_array_bind() {
                    let (sql, values) = key_select_query::<$name>(&[3, 9]).build(PostgresQueryBuilder);
                    assert!(sql.contains(concat!("FROM \"", $table, "\" WHERE")), "{sql}");
                    assert!(sql.contains("= ANY($1)"), "{sql}");
                    assert_eq!(values.0.len(), 1, "the whole batch is one bound array: {sql}");
                }

                /// The rule the transaction-aware write path depends on: a name minted
                /// inside the caller's transaction is handed back to that caller and to
                /// nobody else, because the transaction may still roll it away.
                #[tokio::test]
                async fn a_resolution_made_inside_a_transaction_is_not_published_to_the_cache() {
                    let cache = cache::<$name>();
                    let minted = [(first(), <$key>::from(7))];
                    cache.absorb(&minted, CachePublication::Withhold);
                    assert!(
                        !cache.keys.contains_key(&first()),
                        "an uncommitted mapping must not answer any later resolution in this process"
                    );
                }

                /// The counterpart: a read that saw a committed snapshot is exactly what
                /// may publish, and it is the only thing that ever fills the cache.
                #[tokio::test]
                async fn a_committed_read_publishes_what_it_resolved_to_the_cache() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7))], CachePublication::Publish);
                    assert_eq!(cache.keys.get(&first()), Some(<$key>::from(7)));
                    assert_eq!(cache.names.get(&<$key>::from(7)), Some(first()));
                }

                /// Eviction is safe because a dropped name is a miss like any
                /// other: it is asked of the dictionary again rather than
                /// answered wrongly or refused.
                #[tokio::test]
                async fn a_name_the_cache_has_dropped_is_asked_of_the_dictionary_again() {
                    let cache = cache::<$name>();
                    cache.absorb(&[(first(), <$key>::from(7))], CachePublication::Publish);
                    cache.keys.invalidate(&first());
                    let asked = [first()];
                    let (resolved, missing) = cache.probe(&asked);
                    assert!(resolved.is_empty(), "a dropped name has no cached key to answer with");
                    assert_eq!(missing, vec![&first()]);
                }

                /// Ordering is what keeps two concurrent writers from deadlocking on the
                /// unique index, and deduplication is what keeps one name repeated across
                /// an entity's members from being asked for and minted twice.
                #[test]
                fn names_are_minted_as_one_sorted_distinct_batch() {
                    let (first, second) = (first(), second());
                    let batch = distinct_text(&[&first, &second, &first]);
                    assert_eq!(batch, vec![InternedName::as_str(&second), InternedName::as_str(&first)]);
                }

                /// Another transaction may mint the same name between this one's read
                /// and its insert, so the insert states what happens then rather than
                /// failing.
                #[test]
                fn minting_leaves_a_name_another_writer_already_minted_alone() {
                    let (sql, values) = name_insert_query::<$name>(&[$first]).expect("arity").build(PostgresQueryBuilder);
                    assert!(sql.contains(concat!("INSERT INTO \"", $table, "\" (\"name\")")), "{sql}");
                    assert!(
                        sql.contains("SELECT \"t\" FROM UNNEST($1::text[]) AS \"t\""),
                        "the scalar table-function result is selected through its table alias: {sql}"
                    );
                    assert!(sql.contains("ON CONFLICT (\"name\") DO NOTHING"), "{sql}");
                    assert_eq!(values.0.len(), 1, "{sql}");
                }

                /// A preload reads the oldest names first and stops at what the
                /// budget could hold, so a dictionary far larger than the cache is
                /// never read whole at tenant startup.
                #[test]
                fn a_preload_reads_the_oldest_names_up_to_the_row_limit() {
                    let sql = preload_query::<$name>(100).to_string(PostgresQueryBuilder);
                    assert!(sql.contains(concat!("FROM \"", $table, "\" ORDER BY")), "{sql}");
                    assert!(sql.ends_with("ASC LIMIT 100"), "{sql}");
                }

                /// One array bind rather than a placeholder per name, which is what
                /// keeps a large batch inside the protocol's parameter space.
                #[test]
                fn a_batch_of_names_is_read_back_through_a_single_array_bind() {
                    let (sql, values) = name_select_query::<$name>(&[$first, $second]).build(PostgresQueryBuilder);
                    assert!(sql.contains(concat!("FROM \"", $table, "\" WHERE \"name\" = ANY(")), "{sql}");
                    assert_eq!(values.0.len(), 1, "the whole batch is one bound array: {sql}");
                }

                /// The minting read carries the one fact that decides whether its
                /// hits may be published: whether the caller's transaction has
                /// written anything yet. Nothing else about the read changes.
                #[test]
                fn the_minting_read_reports_whether_the_transaction_still_reads_a_committed_snapshot() {
                    let (sql, values) = held_select_query::<$name>(&[$first]).build(PostgresQueryBuilder);
                    assert!(
                        sql.contains(concat!("pg_current_xact_id_if_assigned() IS NULL AS \"", "snapshot_is_committed", "\"")),
                        "{sql}"
                    );
                    assert!(sql.contains(concat!("FROM \"", $table, "\" WHERE \"name\" = $1")), "{sql}");
                    assert_eq!(values.0.len(), 1, "the flag is computed server-side, not bound: {sql}");
                    assert_eq!(SNAPSHOT_IS_COMMITTED_COLUMN, "snapshot_is_committed");
                }

                /// Only the names the dictionary does not hold are minted, not every
                /// name this process happened not to have cached: a cache miss says
                /// nothing about whether the dictionary holds the name.
                #[test]
                fn only_the_names_the_dictionary_does_not_hold_are_minted() {
                    let asked = [second(), first()];
                    let wanted: Vec<&str> = asked.iter().map(InternedName::as_str).collect();
                    let holds_first = [(first(), <$key>::from(7))];
                    let holds_both = [(first(), <$key>::from(7)), (second(), <$key>::from(9))];

                    assert_eq!(names_not_yet_held(&wanted, &holds_first), vec![InternedName::as_str(&asked[0])]);
                    assert!(
                        names_not_yet_held(&wanted, &holds_both).is_empty(),
                        "a batch the dictionary holds in full creates nothing"
                    );
                }

                /// A freshly warmed cache is inside its check interval, so a
                /// resolution that finds every name cached issues no catalogue
                /// probe: the unroutable pool turns any probe into an error, so
                /// an Ok proves none was issued. This is the invariant the
                /// staleness check must not break: a cached hit stays free.
                #[tokio::test]
                async fn a_warm_cache_does_not_probe_the_database_within_the_check_interval() {
                    let cache = cache::<$name>();
                    assert!(
                        cache.revalidate_epoch(committed_schema_epoch(&cache.pool)).await.is_ok(),
                        "a cache inside its check interval must not probe the database"
                    );
                }
            }
        };
    }

    #[tokio::test]
    async fn a_hit_and_a_miss_each_move_the_lookup_counter() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        let cache = cache::<AttributeName>();
        let cached: AttributeName = "https://example.com/speed".parse()?;
        let uncached: AttributeName = "https://example.com/brand".parse()?;
        cache.keys.insert(cached.clone(), AttributeNameKey::from(7));
        recorder.record_locally(|| cache.probe(&[cached, uncached]).1.len());
        let rendered = recorder.render();
        for outcome in ["hit", "miss"] {
            assert!(
                rendered.contains(&format!(
                    "{NAME_DICTIONARY_LOOKUPS_TOTAL}{{dictionary=\"attribute-names\",outcome=\"{outcome}\"}} 1"
                )),
                "{rendered}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn one_published_name_renders_the_entries_gauge_without_a_second_report() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        let cache = cache::<EntityTypeName>();
        let published: EntityTypeName = "https://example.com/Vehicle".parse()?;
        recorder.record_locally(|| cache.absorb(&[(published, EntityTypeNameKey::from(7))], CachePublication::Publish));
        let rendered = recorder.render();
        let prefix = format!("{NAME_DICTIONARY_ENTRIES}{{dictionary=\"entity-type-names\"}} ");
        let held = rendered
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .and_then(|value| value.parse::<f64>().ok());
        assert!(held.is_some_and(|held| held >= 1.0), "{rendered}");
        Ok(())
    }

    #[tokio::test]
    async fn a_cache_made_through_another_pool_answers_from_and_fills_the_same_memory() -> Result<(), Box<dyn Error>> {
        let cache = cache::<AttributeName>();
        let other = cache.through(&PgPool::connect_lazy_with(PgConnectOptions::new().host("invalid.invalid").port(2)));
        let published: AttributeName = "https://example.com/speed".parse()?;
        cache.absorb(&[(published.clone(), AttributeNameKey::from(7))], CachePublication::Publish);
        // The other pool points nowhere too, so the hit can only come from the memory.
        let resolved = other.lookup(slice::from_ref(&published)).await?;
        pretty_assertions::assert_eq!(resolved.get(&published), Some(AttributeNameKey::from(7)));
        other.keys.invalidate(&published);
        assert!(!cache.keys.contains_key(&published), "an entry one handle drops is gone for the other");
        Ok(())
    }

    #[tokio::test]
    async fn a_lookup_consult_leaves_the_entries_gauge_to_the_writes() -> Result<(), Box<dyn Error>> {
        let recorder = TelemetryRecorder::detached()?;
        let cache = cache::<AttributeName>();
        let cached: AttributeName = "https://example.com/speed".parse()?;
        cache.keys.insert(cached.clone(), AttributeNameKey::from(7));
        recorder.record_locally(|| cache.probe(&[cached]).1.len());
        let rendered = recorder.render();
        assert!(!rendered.contains(NAME_DICTIONARY_ENTRIES), "{rendered}");
        Ok(())
    }

    /// A write that resolves attribute names and then type names after an idle
    /// spell waits for one read of the stamp, and a schema the first read
    /// finds replaced is cleared from both dictionaries.
    #[tokio::test]
    async fn a_replacement_one_dictionary_reads_clears_the_other_without_a_read_of_its_own() -> Result<(), Box<dyn Error>> {
        let (attributes, types) = filled_tenant()?;
        let reads = AtomicUsize::new(0);
        attributes.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        types.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert!(!attributes.keys.contains_key(&"https://example.com/speed".parse::<AttributeName>()?));
        assert!(!types.names.contains_key(&EntityTypeNameKey::from(3)));
        Ok(())
    }

    #[tokio::test]
    async fn an_unchanged_stamp_read_by_one_dictionary_leaves_both_filled() -> Result<(), Box<dyn Error>> {
        let (attributes, types) = filled_tenant()?;
        let reads = AtomicUsize::new(0);
        types.revalidate_epoch(counted_stamp(&reads, Some(1))).await?;
        attributes.revalidate_epoch(counted_stamp(&reads, Some(1))).await?;
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert_eq!(
            attributes.keys.get(&"https://example.com/speed".parse::<AttributeName>()?),
            Some(AttributeNameKey::from(7))
        );
        assert_eq!(
            types.keys.get(&"https://example.com/Vehicle".parse::<EntityTypeName>()?),
            Some(EntityTypeNameKey::from(3))
        );
        Ok(())
    }

    /// A handle made through the background pool holds the same memory, so a
    /// replacement either finds clears it once for both.
    #[tokio::test]
    async fn a_replacement_found_through_another_pool_clears_the_shared_memory() -> Result<(), Box<dyn Error>> {
        let (attributes, _) = filled_tenant()?;
        let other = attributes.through(&PgPool::connect_lazy_with(PgConnectOptions::new().host("invalid.invalid").port(2)));
        let reads = AtomicUsize::new(0);
        other.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        assert!(!attributes.keys.contains_key(&"https://example.com/speed".parse::<AttributeName>()?));
        attributes.absorb(
            &[("https://example.com/speed".parse::<AttributeName>()?, AttributeNameKey::from(9))],
            CachePublication::Publish,
        );
        attributes.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        assert_eq!(
            attributes.keys.get(&"https://example.com/speed".parse::<AttributeName>()?),
            Some(AttributeNameKey::from(9)),
            "a key of the new generation outlives the replacement it was published after"
        );
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        Ok(())
    }

    /// The check is not due once the other dictionary's read found the
    /// replacement, so only the replacement count keeps the stale memory from
    /// answering.
    #[tokio::test]
    async fn memory_from_before_a_replacement_another_dictionary_found_answers_nothing() -> Result<(), Box<dyn Error>> {
        let (attributes, types) = filled_tenant()?;
        let reads = AtomicUsize::new(0);
        attributes.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        assert_eq!(types.names_held(&[EntityTypeNameKey::from(3)]), None);
        types.revalidate_epoch(counted_stamp(&reads, Some(2))).await?;
        types.absorb(
            &[("https://example.com/Vehicle".parse::<EntityTypeName>()?, EntityTypeNameKey::from(5))],
            CachePublication::Publish,
        );
        assert_eq!(
            types.names_held(&[EntityTypeNameKey::from(5)]),
            Some(
                [(EntityTypeNameKey::from(5), "https://example.com/Vehicle".parse::<EntityTypeName>()?)]
                    .into_iter()
                    .collect()
            )
        );
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        Ok(())
    }

    name_cache_tests!(
        attribute_names,
        AttributeName,
        AttributeNameKey,
        "https://example.com/speed",
        "https://example.com/brand",
        "attribute_names"
    );
    name_cache_tests!(
        entity_type_names,
        EntityTypeName,
        EntityTypeNameKey,
        "https://example.com/Vehicle",
        "https://example.com/Building",
        "entity_type_names"
    );
}
