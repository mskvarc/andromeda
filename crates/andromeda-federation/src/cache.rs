//! Cached forwarded GET responses (clause 6.3.17, `cacheDuration` of clause 5.2.34).
//!
//! A registration that declares `management.cacheDuration` lets the broker
//! reuse a previous response to the same forwarded `GET /entities` or
//! `GET /entities/{id}` until the duration elapses; clause 6.3.17 requires
//! every such reuse to be flagged with the 110 warning. The cache key carries
//! the registration's `modifiedAt`, so an updated registration never answers
//! from entries built under its previous definition, and a deleted one is
//! never selected at all.
//!
//! A cached answer outlives its exchange by as long as a client's registration
//! says, so the cache holds no answer against the budget of those being read,
//! and bounds what it holds itself, by number and by size.

use crate::outcome::ForwardedResponse;
use andromeda_configuration::schema::federation::ResponseCacheConfig;
use andromeda_http_headers::ngsild_warning::{NgsiLdWarning, WarnCode};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use iri_rs::IriBuf;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use thiserror::Error;
use url::Url;

/// Whether a forwarded GET targets one of the two resources clause 6.3.17
/// allows caching for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cacheability {
    /// `GET /entities` or `GET /entities/{id}`.
    Cacheable,
    /// Any other forwarded GET.
    Uncacheable,
}

/// What identifies one cached response: the registration as defined at the
/// time, the exact forwarded URL and the representation it was asked in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    /// The registration the response came from.
    registration: Identifier,
    /// The registration's definition version.
    modified_at: DateTime<Utc>,
    /// The forwarded URL, query included.
    url: Url,
    /// The context URL the request named in its one context `Link`.
    context: Option<IriBuf>,
}

impl CacheKey {
    /// The key of one forwarded GET.
    pub(crate) fn new(registration: &ContextSourceRegistration, url: &Url, context: Option<&IriBuf>) -> CacheKey {
        CacheKey {
            registration: registration.id.clone(),
            modified_at: registration.lifecycle.modified_at,
            url: url.clone(),
            context: context.cloned(),
        }
    }
}

/// A cached response served again within its `cacheDuration`.
#[derive(Debug, Error)]
#[error("cached response of registration {registration} reused within its cacheDuration")]
struct CachedResponseReused<'a> {
    /// The registration the response came from.
    registration: &'a Identifier,
}

/// One cached response and when it stops being reusable.
#[derive(Debug, Clone)]
struct CachedResponse {
    /// What the source answered with.
    response: ForwardedResponse,
    /// The instant the `cacheDuration` elapses.
    expires_at: Instant,
}

/// The cache has no room for one more answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the cache of forwarded responses is full")]
struct CacheFull;

/// The bytes the answer of `response` takes in the cache.
fn size_of(response: &ForwardedResponse) -> u64 {
    u64::try_from(response.body.len()).unwrap_or(u64::MAX)
}

/// The bounded cache of forwarded GET responses.
#[derive(Debug)]
pub(crate) struct ForwardedGetCache {
    /// The live entries.
    entries: DashMap<CacheKey, CachedResponse>,
    /// The bytes of their answers.
    size: AtomicU64,
    /// A cache of as many entries stops admitting.
    max_entries: usize,
    /// So does one with no room for the answer in as many bytes.
    max_size: u64,
}

impl ForwardedGetCache {
    /// A cache holding what `config` admits.
    pub(crate) fn configured(config: &ResponseCacheConfig) -> ForwardedGetCache {
        ForwardedGetCache {
            entries: DashMap::new(),
            size: AtomicU64::new(0),
            max_entries: config.max_entries.get(),
            max_size: config.max_size.as_u64(),
        }
    }

    /// The `cacheDuration` of a registration, when it declares one.
    pub(crate) fn duration_of(registration: &ContextSourceRegistration) -> Option<Duration> {
        registration.access.management.as_ref()?.cache_duration?.to_std()
    }

    /// A still-valid cached response, tagged with the 110 warning clause 6.3.17 requires.
    pub(crate) fn lookup(&self, key: &CacheKey) -> Option<ForwardedResponse> {
        let now = Instant::now();
        let entry = self.entries.get(key)?;
        if entry.expires_at <= now {
            drop(entry);
            if let Some((_, expired)) = self.entries.remove_if(key, |_, entry| entry.expires_at <= now) {
                self.give_back(&expired);
            }
            return None;
        }
        let mut response = entry.response.clone(); // clone: the cache keeps its copy for the next hit
        response.warnings.push(NgsiLdWarning::new(
            WarnCode::ResponseIsStale,
            CachedResponseReused {
                registration: &key.registration,
            },
        ));
        Some(response)
    }

    /// Remember a fresh response for `duration`, if there is room for it once
    /// every expired one is gone.
    pub(crate) fn store(&self, key: CacheKey, response: &ForwardedResponse, duration: Duration) {
        if let Err(CacheFull) = self.make_room(size_of(response)) {
            return;
        }
        let fresh = CachedResponse {
            response: ForwardedResponse {
                body: response.body.detached(),
                ..response.clone() // clone: the cache keeps its own copy beside the response being returned
            },
            expires_at: Instant::now() + duration,
        };
        if let Some(replaced) = self.entries.insert(key, fresh) {
            self.give_back(&replaced);
        }
    }

    /// Take room for one more answer of `size` bytes, dropping every expired one
    /// when there is none.
    fn make_room(&self, size: u64) -> Result<(), CacheFull> {
        if self.take(size).is_ok() {
            return Ok(());
        }
        let now = Instant::now();
        self.entries.retain(|_, entry| {
            let is_reusable = entry.expires_at > now;
            if !is_reusable {
                self.give_back(entry);
            }
            is_reusable
        });
        self.take(size)
    }

    /// Take room for one more answer of `size` bytes.
    fn take(&self, size: u64) -> Result<(), CacheFull> {
        if self.entries.len() >= self.max_entries {
            return Err(CacheFull);
        }
        self.size
            .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                held.checked_add(size).filter(|total| *total <= self.max_size)
            })
            .map(|_held| ())
            .map_err(|_held| CacheFull)
    }

    /// Give back the room `gone` took.
    fn give_back(&self, gone: &CachedResponse) {
        self.size.fetch_sub(size_of(&gone.response), Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        cache::{CacheKey, ForwardedGetCache},
        outcome::ForwardedResponse,
        source_continuation::SourceContinuation,
    };
    use andromeda_configuration::{human_byte_size::HumanByteSize, schema::federation::ResponseCacheConfig};
    use andromeda_http_headers::ngsild_warning::WarnCode;
    use andromeda_jsonld::context_spec::ContextSpec;
    use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
    use bytes::Bytes;
    use sonic_rs::json;
    use std::{num::NonZeroUsize, time::Duration};
    use url::Url;

    /// A cache of at most `entries` answers and `bytes` bytes of them.
    fn cache(entries: usize, bytes: u64) -> ForwardedGetCache {
        ForwardedGetCache::configured(&ResponseCacheConfig {
            max_entries: NonZeroUsize::new(entries).expect("a positive capacity"),
            max_size: HumanByteSize::b(bytes),
        })
    }

    /// The key of a query for the entities of `entity_type`.
    fn key_of(entity_type: &str) -> CacheKey {
        let url = format!("https://peer.example.org/ngsi-ld/v1/entities?type={entity_type}");
        CacheKey::new(
            &registration(Some("PT10S"), "2024-01-01T00:00:00Z"),
            &Url::parse(&url).expect("valid URL"),
            None,
        )
    }

    fn response(body: &str) -> ForwardedResponse {
        ForwardedResponse {
            body: Bytes::copy_from_slice(body.as_bytes()).into(),
            naming: Box::new(ContextSpec::none()),
            warnings: Vec::new(),
            entity_map: None,
            continuation: SourceContinuation::Complete,
            partial_page: None,
        }
    }

    fn registration(cache_duration: Option<&str>, modified_at: &str) -> ContextSourceRegistration {
        let mut document = json!({
            "id": "urn:ngsi-ld:csr:1",
            "type": "ContextSourceRegistration",
            "endpoint": "https://peer.example.org",
            "information": [{"entities": [{"type": "https://example.org/Vehicle"}]}],
            "status": "ok",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": modified_at
        });
        if let Some(cache_duration) = cache_duration {
            document["management"] = json!({"cacheDuration": cache_duration});
        }
        sonic_rs::from_value(&document).expect("valid registration")
    }

    fn url() -> Url {
        Url::parse("https://peer.example.org/ngsi-ld/v1/entities?type=Vehicle").expect("valid URL")
    }

    #[test]
    fn a_hit_within_the_duration_carries_the_110_warning() {
        let cache = cache(8, 1_000);
        let registration = registration(Some("PT10S"), "2024-01-01T00:00:00Z");
        let key = CacheKey::new(&registration, &url(), None);
        assert!(cache.lookup(&key).is_none());
        cache.store(key.clone(), &response(r#"[{"id":"urn:ngsi-ld:Vehicle:1"}]"#), Duration::from_secs(10));
        let hit = cache.lookup(&key).expect("hit");
        pretty_assertions::assert_eq!(&*hit.body, br#"[{"id":"urn:ngsi-ld:Vehicle:1"}]"#.as_slice());
        assert!(matches!(hit.warnings.as_slice(), [warning] if warning.code() == WarnCode::ResponseIsStale));
    }

    #[test]
    fn an_expired_entry_is_a_miss_and_is_evicted() {
        let cache = cache(8, 1_000);
        let registration = registration(Some("PT10S"), "2024-01-01T00:00:00Z");
        let key = CacheKey::new(&registration, &url(), None);
        cache.store(key.clone(), &response("[]"), Duration::ZERO);
        assert!(cache.lookup(&key).is_none());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn an_updated_registration_never_answers_from_its_previous_entries() {
        let cache = cache(8, 1_000);
        let before = registration(Some("PT10S"), "2024-01-01T00:00:00Z");
        let after = registration(Some("PT10S"), "2024-06-01T00:00:00Z");
        cache.store(CacheKey::new(&before, &url(), None), &response("[]"), Duration::from_secs(10));
        assert!(cache.lookup(&CacheKey::new(&after, &url(), None)).is_none());
    }

    #[test]
    fn a_full_cache_stops_admitting_rather_than_growing() {
        let cache = cache(1, 1_000);
        let registration = registration(Some("PT10S"), "2024-01-01T00:00:00Z");
        let first = CacheKey::new(&registration, &url(), None);
        let second = CacheKey::new(
            &registration,
            &Url::parse("https://peer.example.org/ngsi-ld/v1/entities?type=Car").expect("valid URL"),
            None,
        );
        cache.store(first, &response("[]"), Duration::from_secs(10));
        cache.store(second.clone(), &response("[]"), Duration::from_secs(10));
        assert!(cache.lookup(&second).is_none());
        pretty_assertions::assert_eq!(cache.entries.len(), 1);
    }

    /// Each answer takes its bytes until it expires or a later one takes its place.
    #[test]
    fn a_cache_without_room_for_the_bytes_of_an_answer_stops_admitting() {
        let cache = cache(8, 10);
        cache.store(key_of("Car"), &response("[1,2,3]"), Duration::from_secs(10));
        cache.store(key_of("Bus"), &response("[1,2]"), Duration::from_secs(10));
        assert!(cache.lookup(&key_of("Bus")).is_none(), "7 of 10 bytes are taken");
        cache.store(key_of("Car"), &response("[]"), Duration::from_secs(10));
        pretty_assertions::assert_eq!(cache.lookup(&key_of("Car")).map(|hit| hit.body.len()), Some(2));
        cache.store(key_of("Bus"), &response("[1,2]"), Duration::from_secs(10));
        assert!(cache.lookup(&key_of("Bus")).is_some(), "the replaced answer gave its bytes back");
    }

    #[test]
    fn an_expired_answer_gives_its_bytes_back() {
        let cache = cache(8, 7);
        cache.store(key_of("Car"), &response("[1,2,3]"), Duration::ZERO);
        cache.store(key_of("Bus"), &response("[4,5,6]"), Duration::ZERO);
        assert!(cache.lookup(&key_of("Bus")).is_none(), "it has expired");
        cache.store(key_of("Van"), &response("[7,8,9]"), Duration::from_secs(10));
        assert!(cache.lookup(&key_of("Van")).is_some());
    }

    #[test]
    fn the_duration_comes_from_the_registration_management() {
        pretty_assertions::assert_eq!(
            ForwardedGetCache::duration_of(&registration(Some("PT10S"), "2024-01-01T00:00:00Z")),
            Some(Duration::from_secs(10))
        );
        assert!(ForwardedGetCache::duration_of(&registration(None, "2024-01-01T00:00:00Z")).is_none());
    }
}
