//! How long a reload of the subscription cache keeps every matcher of the
//! branch waiting: the exclusive guard it takes over the candidate indexes.
//!
//! A reader beside the reload asks the cache for its size in a loop and keeps
//! the longest any one ask waited. Each ask takes the shared guard, so the
//! longest wait is the longest the reload held the exclusive one, plus the
//! reader's own scheduling. Every reload replaces a full index of the same
//! listing, as a reload after a lagged change stream does.

use crate::{SetupError, geo_match::corner};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_query::{filter::language_matching::LanguageMatching, geo::geo_constraint::GeoConstraint, name_stage::Expanded};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_subscription::{
    answering_store::{AnsweringStore, ListedSubscription},
    cache::SubscriptionCache,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use criterion::{BenchmarkId, Criterion};
use futures::executor::block_on;
use std::{
    hint::black_box,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

/// Whether the listed Subscriptions carry a `geoQ`.
#[derive(Clone, Copy, Debug, strum::Display)]
#[strum(serialize_all = "kebab-case")]
enum Listing {
    /// Every Subscription is routed by its type.
    Plain,
    /// Every Subscription carries `near;maxDistance==200` around a corner of
    /// the city grid, and is routed by its place.
    Geo,
}

/// `near;maxDistance==200` around the grid corner `cell` on `location`.
fn near(cell: u32) -> Result<GeoConstraint<Expanded>, SetupError> {
    let (longitude, latitude) = corner(cell, 0.0);
    Ok(serde_json::from_str(&format!(
        r#"{{"georel": "near;maxDistance==200", "geometry": "Point", "coordinates": [{longitude}, {latitude}], "geoproperty": "{}"}}"#,
        LOCATION.as_str()
    ))?)
}

/// A store listing `count` active Subscriptions shaped as `listing` says.
fn store(count: u32, listing: Listing) -> Result<AnsweringStore, SetupError> {
    let listed = (1..=count)
        .map(|key| {
            Ok(ListedSubscription {
                id: format!("urn:ngsi-ld:Subscription:{key}").parse()?,
                geo_q: match listing {
                    Listing::Plain => None,
                    Listing::Geo => Some(near(key.wrapping_mul(7_919))?),
                },
            })
        })
        .collect::<Result<_, SetupError>>()?;
    Ok(AnsweringStore::listing(listed))
}

/// The longest one shared guard on the live branch waited while `cache`
/// reloaded the listing of `store`.
fn longest_wait(cache: &SubscriptionCache, store: &AnsweringStore) -> Result<Duration, SetupError> {
    let reloading = AtomicBool::new(true);
    let reading = AtomicBool::new(false);
    thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut longest = Duration::ZERO;
            while reloading.load(Ordering::Acquire) {
                let asked = Instant::now();
                black_box(cache.len(&ContextTarget::Live));
                longest = longest.max(asked.elapsed());
                reading.store(true, Ordering::Release);
            }
            longest
        });
        while !reading.load(Ordering::Acquire) {
            thread::yield_now();
        }
        let reloaded = block_on(cache.reload(&ContextTarget::Live, store));
        reloading.store(false, Ordering::Release);
        let longest = reader.join().map_err(|_| SetupError::Reader)?;
        reloaded?;
        Ok(longest)
    })
}

/// The longest wait a reload of 10 000 and of 100 000 Subscriptions, with and
/// without a `geoQ`, imposes on a matcher of the branch.
pub(crate) fn one_reload_beside_a_matcher(criterion: &mut Criterion) -> Result<(), SetupError> {
    let mut group = criterion.benchmark_group("reload-guard");
    group.sample_size(10);
    for count in [10_000, 100_000] {
        for listing in [Listing::Plain, Listing::Geo] {
            let store = store(count, listing)?;
            let cache = SubscriptionCache::new(TenantRef::UnnamedDefault, LanguageMatching::TagEquality);
            block_on(cache.reload(&ContextTarget::Live, &store))?;
            let listed = usize::try_from(count)?;
            let cached = cache.len(&ContextTarget::Live);
            if cached != listed {
                return Err(SetupError::Cached { listed, cached });
            }
            let mut failure = None;
            group.bench_with_input(BenchmarkId::new(listing.to_string(), count), &store, |bencher, store| {
                bencher.iter_custom(|reloads| {
                    (0..reloads).fold(Duration::ZERO, |total, _| match longest_wait(&cache, store) {
                        Ok(wait) => total.saturating_add(wait),
                        Err(error) => {
                            failure.get_or_insert(error);
                            total
                        }
                    })
                });
            });
            if let Some(error) = failure {
                return Err(error);
            }
        }
    }
    group.finish();
    Ok(())
}
