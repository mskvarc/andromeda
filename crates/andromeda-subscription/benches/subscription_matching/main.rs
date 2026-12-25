//! How long a `q` filter takes to evaluate over one Entity, and how long one
//! change takes to match against many Subscriptions of one entity type.
//!
//! The in-memory reading of clause 4.9 runs once per candidate Subscription
//! per change, so these measure the costs a change of it moves: one filter
//! over one Entity of twenty Attributes, one change against a thousand to a
//! hundred thousand Subscriptions sharing ten filters, one change against
//! Subscriptions whose filters each need an Attribute the Entity lacks, and
//! one change against many `geoQ` Subscriptions placed over a city, and how
//! long a reload of the subscription cache keeps a matcher waiting.

mod geo_match;
mod reload;

use andromeda_context_commit::{
    change_event::ChangeEvent,
    store_instant::StoreInstant,
    subscription_key::{SubscriptionKey, SubscriptionKeyOutOfRange},
};
use andromeda_ngsi_ld_entity::{
    entity_state::EntityState,
    reads::{
        attribute_change::{AttributeChange, AttributeChangeKind},
        attribute_instance_key::AttributeInstanceKey,
    },
    refusal::EntityRefusal,
};
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRelParseError, geojson::GeometryError};
use andromeda_ngsi_ld_lexicon::{identifier::IdentifierParseError, reference::NgsiLdReferenceError};
use andromeda_ngsi_ld_model::{
    entity_change::{EntityChange, EntityLifecycle},
    entity_selector::EntitySelector,
    notification::{ChangeOrigin, NotificationTrigger},
    subscription::{SubscriptionStatus, standing::SubscriptionStanding},
};
use andromeda_ngsi_ld_query::{
    filter::{Filter, compiled_filter::CompiledFilter, filter_error::FilterError, language_matching::LanguageMatching, reading::filter_reading::FilterReading},
    name_stage::{Expanded, Written},
    projection::expanded_projection::ExpandedProjection,
    term_expander::TermExpansionError,
    type_selection::{TypeSelection, type_selection_error::TypeSelectionError},
};
use andromeda_ngsi_ld_query_evaluation::{
    q::{
        filter_run::filter_holds,
        prepared_filter::PreparedFilter,
        term_memo::{TermInterner, TermMemo},
    },
    queried_entity::linked_entities::NoLinkedEntities,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_subscription::{
    candidate_index::CandidateIndex,
    compiled::CompiledSubscription,
    error::SubscriptionError,
    geo_filter::SubscriptionGeoFilter,
    geo_routing::Placement,
    indexed_subscription::IndexedSubscription,
    matching::{matches_entity_filters, matches_entity_filters_memoised},
    notified_members::NotifiedMembers,
    notifying_since::NotifyingSince,
    subscription_query::SubscriptionQuery,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::{DateTime, Utc};
use criterion::{BenchmarkId, Criterion};
use iri_rs::{Iri, iri};
use std::{
    hint::black_box,
    num::{NonZeroU32, TryFromIntError},
    sync::Arc,
};
use url::Url;

/// The vocabulary every benchmark attribute is a term of.
const VOCABULARY: Iri<&'static str> = iri!("https://example.com/");

/// The entity type every benchmark Entity and Subscription has.
const ENTITY_TYPE: Iri<&'static str> = iri!("https://example.com/Vehicle");

/// A Vehicle of twenty Attributes, numbers, strings and Booleans, `a9`
/// holding a sub-property, as expanded JSON-LD.
const VEHICLE: &[u8] = include_bytes!("../vehicle.jsonld");

/// Ten filters spanning the operators and the attribute families, each over
/// an Attribute the benchmark Entity holds.
const FILTERS: [&str; 10] = [
    "a0==10",
    "a1!=\"x\"",
    "a2>5;a3<100",
    "a4==1..50|a5",
    "a1~=\"^v.*\"",
    "a5!~=\"z\"",
    "a6==1,2,3,8",
    "a9.s0==\"sub\"",
    "a7==true;a11!=false",
    "(a12>1|a13<0);a13==\"v13\"",
];

/// Why a benchmark could not be set up.
#[derive(Debug, thiserror::Error)]
enum SetupError {
    /// A filter is not a filter.
    #[error("a filter does not parse")]
    Filter(#[from] FilterError),
    /// A filter names a term where an absolute IRI has to stand.
    #[error("a filter does not expand")]
    Expansion(#[from] TermExpansionError),
    /// An entity type is not a type selection.
    #[error("an entity type is not valid")]
    TypeSelection(#[from] TypeSelectionError),
    /// The Entity does not decode.
    #[error("the entity does not decode")]
    Entity(#[from] EntityRefusal),
    /// A name is not a name.
    #[error("a name is not valid")]
    Name(#[from] NgsiLdReferenceError),
    /// An identifier is not an identifier.
    #[error("an identifier is not valid")]
    Identifier(#[from] IdentifierParseError),
    /// A Subscription key is out of range.
    #[error("a subscription key is out of range")]
    Key(#[from] SubscriptionKeyOutOfRange),
    /// A `georel` is not a relation.
    #[error("a georel does not parse")]
    GeoRel(#[from] GeoRelParseError),
    /// A reference geometry is not a geometry.
    #[error("a geometry does not parse")]
    Geometry(#[from] GeometryError),
    /// A change notified another number of Subscriptions than its fixture places.
    #[error("the change notified {0} Subscriptions")]
    Notified(usize),
    /// The endpoint is not a URL.
    #[error("the endpoint is not a URL")]
    Endpoint(#[from] url::ParseError),
    /// A listed `geoQ` does not read as a geo-query.
    #[error("a listed geoQ does not read")]
    ListedGeoQ(#[from] sonic_rs::Error),
    /// The cache could not reload the listing.
    #[error("the cache could not reload")]
    Reload(#[from] SubscriptionError),
    /// A Subscription count does not fit the platform's sizes.
    #[error("a subscription count does not fit")]
    Count(#[from] TryFromIntError),
    /// The cache holds another number of Subscriptions than the listing it reloaded.
    #[error("the cache holds {cached} Subscriptions after reloading a listing of {listed}")]
    Cached {
        /// How many Subscriptions the listing holds.
        listed: usize,
        /// How many Subscriptions the cache holds.
        cached: usize,
    },
    /// The reader beside a reload panicked.
    #[error("the reader beside a reload panicked")]
    Reader,
}

/// The `q` text `filter` with every attribute name written as an expanded
/// IRI.
fn expanded(filter: &str) -> Result<Filter<Expanded>, SetupError> {
    let mut text = String::with_capacity(filter.len() * 4);
    let mut quoted = false;
    let mut name = String::new();
    for character in filter.chars().chain(['\0']) {
        if !quoted && (character.is_ascii_alphanumeric() || character == '_') && (!name.is_empty() || character.is_ascii_alphabetic()) {
            name.push(character);
            continue;
        }
        if !name.is_empty() {
            if name == "true" || name == "false" {
                text.push_str(&name);
            } else {
                text.extend(['"']);
                text.push_str(VOCABULARY.as_str());
                text.push_str(&name);
                text.extend(['"']);
            }
            name.clear();
        }
        if character == '"' {
            quoted = !quoted;
        }
        if character != '\0' {
            text.push(character);
        }
    }
    Ok(text.parse::<Filter<Written>>()?.into_expanded()?)
}

/// The creation of the Vehicle.
fn creation() -> Result<ChangeEvent, SetupError> {
    Ok(ChangeEvent::builder()
        .entity_id("urn:ngsi-ld:Vehicle:1".parse()?)
        .entity_types(vec![ENTITY_TYPE.as_str().parse()?])
        .change(EntityChange::new(
            EntityLifecycle::Created,
            vec![AttributeChange {
                key: AttributeInstanceKey {
                    attr: format!("{}a0", VOCABULARY.as_str()).parse()?,
                    dataset_id: None,
                },
                kind: AttributeChangeKind::Created,
            }],
        ))
        .occurred_at(Utc::now())
        .origin(ChangeOrigin::Local)
        .build())
}

/// A Subscription to every Vehicle, keyed `key`, filtering on `q` and `geo_q`.
fn subscription(key: i64, q: Option<Filter<Expanded>>, geo_q: SubscriptionGeoFilter, terms: &TermInterner) -> Result<CompiledSubscription, SetupError> {
    let mut subscription = CompiledSubscription {
        id: format!("urn:ngsi-ld:Subscription:{key}").parse()?,
        key: SubscriptionKey::try_from(key)?,
        standing: SubscriptionStanding {
            status: SubscriptionStatus::Active,
            expires_at: None,
        },
        endpoint_uri: Url::parse("http://example.com/notify")?,
        endpoint_accept: None,
        endpoint_receiver_info: None,
        endpoint_notifier_info: None,
        endpoint_cooldown: None,
        endpoint_timeout: None,
        triggers: vec![NotificationTrigger::EntityCreated],
        watched_attrs: None,
        selectors: vec![EntitySelector {
            id: None,
            id_pattern: None,
            type_: ENTITY_TYPE
                .as_str()
                .parse::<TypeSelection<Expanded>>()
                .map_err(|_not_expanded| TermExpansionError::NotAnIri)?,
        }],
        throttling_secs: None,
        time_interval_secs: None,
        notification_attributes: Vec::new(),
        notification_format: None,
        notification_sys_attrs: SysAttrsInclusion::Strip,
        notification_show_changes: false,
        jsonld_context: None,
        notifying_since: NotifyingSince {
            active: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
            selected: StoreInstant::new(DateTime::<Utc>::MIN_UTC),
        },
        compiled_q: q.map(|q| SubscriptionQuery::new(CompiledFilter::new(q, LanguageMatching::TagEquality))),
        compiled_geo_q: geo_q,
        compiled_scope_q: None,
        dataset_id: None,
        notification_join: None,
        notification_join_level: NonZeroU32::MIN,
        local_only: false,
        split_entities: None,
        ngsild_conformance: None,
        lang: None,
        notification_projection: ExpandedProjection::default(),
        notified_members: NotifiedMembers::default(),
    };
    subscription.number_terms(terms);
    Ok(subscription)
}

/// An index of `count` Subscriptions whose filters cycle through `filters`.
fn index_of(count: i64, filters: &[Filter<Expanded>], terms: &TermInterner) -> Result<CandidateIndex, SetupError> {
    let mut index = CandidateIndex::new(TenantRef::UnnamedDefault);
    for (key, filter) in (1..=count).zip(filters.iter().cycle()) {
        let compiled = subscription(key, Some(filter.clone()), SubscriptionGeoFilter::Unrestricted, terms)?;
        index.insert(IndexedSubscription::new(Arc::new(compiled)));
    }
    Ok(index)
}

/// What every benchmark reads.
struct Fixture {
    /// The Vehicle every filter is evaluated over.
    entity: EntityState,
    /// The creation of the Vehicle.
    change: ChangeEvent,
    /// The ten filters, expanded.
    filters: Vec<Filter<Expanded>>,
    /// Ten filters each needing an Attribute the Vehicle lacks.
    absent: Vec<Filter<Expanded>>,
    /// The numbers of the terms of every Subscription.
    terms: TermInterner,
}

impl Fixture {
    /// Build what every benchmark reads.
    fn new() -> Result<Fixture, SetupError> {
        Ok(Fixture {
            entity: EntityState::from_slice(VEHICLE)?,
            change: creation()?,
            filters: FILTERS.iter().map(|filter| expanded(filter)).collect::<Result<_, _>>()?,
            absent: (0..10)
                .map(|position| expanded(&format!("a{position}==1;absent{position}>0")))
                .collect::<Result<_, _>>()?,
            terms: TermInterner::new(),
        })
    }

    /// The Subscriptions `index` holds that a change of the Vehicle notifies.
    fn notified(&self, index: &CandidateIndex) -> usize {
        index
            .find_matching(&self.change, Placement::Unprobed)
            .matched
            .iter()
            .filter(|subscription| matches_entity_filters(subscription, &self.entity, NoLinkedEntities))
            .count()
    }

    /// The Subscriptions `index` holds that a change of the Vehicle notifies,
    /// a term the Subscriptions share decided once.
    fn notified_memoised(&self, index: &CandidateIndex, memo: &mut TermMemo) -> usize {
        memo.begin_pass();
        index
            .find_matching(&self.change, Placement::Unprobed)
            .matched
            .iter()
            .filter(|subscription| matches_entity_filters_memoised(subscription, &self.entity, NoLinkedEntities, memo, None))
            .count()
    }
}

/// Each filter evaluated over the Vehicle, as its reading and as the
/// preparation the matching path runs.
fn one_filter_over_one_entity(criterion: &mut Criterion, fixture: &Fixture) {
    let mut group = criterion.benchmark_group("evaluate");
    for (position, expr) in fixture.filters.iter().enumerate() {
        let reading = FilterReading::of(expr, LanguageMatching::TagEquality);
        group.bench_with_input(BenchmarkId::new("filter", position), &reading, |bencher, reading| {
            bencher.iter(|| filter_holds(black_box(reading), &fixture.entity, NoLinkedEntities));
        });
    }
    group.finish();
    let mut group = criterion.benchmark_group("evaluate-prepared");
    for (position, expr) in fixture.filters.iter().enumerate() {
        let prepared = PreparedFilter::new(&FilterReading::of(expr, LanguageMatching::TagEquality));
        group.bench_with_input(BenchmarkId::new("filter", position), &prepared, |bencher, prepared| {
            bencher.iter(|| prepared.holds(black_box(&fixture.entity), NoLinkedEntities));
        });
    }
    group.finish();
}

/// One change against many Subscriptions sharing ten filters.
fn one_change_against_many_subscriptions(criterion: &mut Criterion, fixture: &Fixture) -> Result<(), SetupError> {
    let mut group = criterion.benchmark_group("match");
    group.sample_size(10);
    for count in [1_000, 10_000, 100_000] {
        let index = index_of(count, &fixture.filters, &fixture.terms)?;
        group.bench_with_input(BenchmarkId::new("subscriptions", count), &index, |bencher, index| {
            bencher.iter(|| fixture.notified(black_box(index)));
        });
        group.bench_with_input(BenchmarkId::new("subscriptions-memoised", count), &index, |bencher, index| {
            let mut memo = TermMemo::new(&fixture.terms);
            bencher.iter(|| fixture.notified_memoised(black_box(index), &mut memo));
        });
    }
    group.finish();
    Ok(())
}

/// One change against Subscriptions whose filters each need an
/// Attribute the Vehicle lacks.
fn one_change_against_subscriptions_needing_an_absent_attribute(criterion: &mut Criterion, fixture: &Fixture) -> Result<(), SetupError> {
    let index = index_of(10_000, &fixture.absent, &fixture.terms)?;
    let mut group = criterion.benchmark_group("match-absent");
    group.sample_size(10);
    group.bench_function("subscriptions/10000", |bencher| bencher.iter(|| fixture.notified(black_box(&index))));
    group.bench_function("subscriptions-memoised/10000", |bencher| {
        let mut memo = TermMemo::new(&fixture.terms);
        bencher.iter(|| fixture.notified_memoised(black_box(&index), &mut memo));
    });
    group.finish();
    Ok(())
}

/// Run every benchmark, or fail with the reason the fixture cannot be built.
fn main() -> Result<(), SetupError> {
    let fixture = Fixture::new()?;
    let mut criterion = Criterion::default().configure_from_args();
    one_filter_over_one_entity(&mut criterion, &fixture);
    one_change_against_many_subscriptions(&mut criterion, &fixture)?;
    one_change_against_subscriptions_needing_an_absent_attribute(&mut criterion, &fixture)?;
    geo_match::one_change_against_many_placed_subscriptions(&mut criterion, &fixture.terms)?;
    reload::one_reload_beside_a_matcher(&mut criterion)?;
    criterion.final_summary();
    Ok(())
}
