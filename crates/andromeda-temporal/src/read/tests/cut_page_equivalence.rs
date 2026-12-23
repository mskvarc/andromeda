//! A page answered one Entity at a time at the cut its streams' edges settle
//! (clause 6.3.10), against the same page read whole, over generated
//! histories: the refusal of an edge group above the bound, the range and its
//! continuation, and every Entity the page answers with, the attributes the
//! cut empties among them.

use crate::{
    error::TemporalError,
    instance_limits::TemporalInstanceLimits,
    port::{
        history_reader::TemporalHistoryReader,
        read_scope::{ScopeReach, TemporalReadScope},
    },
    read::{
        emptied_entity::EmptiedEntity,
        query::answers,
        rendered_entity::{EntityHistoryPage, render_history_page},
        tests::minute,
    },
    service::{TemporalRange, TemporalService},
    service_limits::TemporalServiceLimits,
    streamed_page::SelectedPage,
    stub_broker::{StubBroker, limits, live_target, service_reading_under, uri},
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    identifier::Identifier,
    instance_identity::InstanceIdentity,
    temporal_format::TemporalFormat,
    time_prop::TimeProp,
};
use andromeda_ngsi_ld_model::temporal::{
    StreamExtent,
    TemporalHistoryRow,
    TemporalValue,
    evolution_instance::EvolutionInstance,
    temporal_document::TemporalDocument,
    temporal_history::TemporalHistory,
};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    page_reach::PageReach,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_page::{DirectedPage, InstancePage, PageDirection},
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_render::temporal::page_cut::PageCounting;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{DateTime, Utc};
use proptest::{collection::vec, prelude::*};
use std::{collections::HashMap, num::NonZeroU32, sync::Arc};
use tokio::runtime::Builder;

/// The answer a page gives before and while its Entities are written.
#[derive(Debug, PartialEq)]
enum Answer {
    /// Refused for the edge group of the size given.
    Refused(u64),
    /// Answered with the range given, `None` when no stream was cut, and the
    /// Entities given, in the page's order.
    Answered(Option<TemporalRange>, Vec<TemporalDocument>),
}

/// The query of every instance observed over `interval`, walked as `page`.
fn compiled(page: InstancePage, interval: TimeInterval) -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).interval(interval).build())
        .instances(InstanceSelection::builder().page(page).build())
        .representation(
            Representation::builder()
                .format(TemporalFormat::Normalized)
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

/// An interval of one of the four relations over the minutes `lower` and
/// `upper`.
fn interval(relation: u8, lower: i64, upper: i64) -> TimeInterval {
    match relation % 4 {
        0 => TimeInterval::Unbounded,
        1 => TimeInterval::After(minute(lower)),
        2 => TimeInterval::Between {
            from: minute(lower),
            to: minute(upper),
        },
        _ => TimeInterval::Before(minute(upper)),
    }
}

fn vehicle(number: usize) -> Identifier {
    uri(&format!("urn:ngsi-ld:Vehicle:{number}"))
}

/// One row of the stream numbered `stream` of vehicle `entity`, the
/// `ordinal`-th of its instances, observed at `instant`. The first three
/// streams are attributes of their own, `s1` a Relationship, and the rest
/// datasets of them.
fn row(entity: usize, stream: usize, ordinal: usize, instant: DateTime<Utc>, extent: StreamExtent) -> TemporalHistoryRow {
    let (attribute_type, value) = match stream % 3 {
        1 => (
            AttributeType::Relationship,
            TemporalValue::Uri(uri(&format!("urn:ngsi-ld:Target:{ordinal}")).as_uri().clone()),
        ),
        _ => (
            AttributeType::Property,
            TemporalValue::Number {
                number: JsonNumber::from(i64::try_from(ordinal).expect("a small ordinal")),
                datatype: None,
            },
        ),
    };
    TemporalHistoryRow {
        attribute_name: format!("https://example.com/s{}", stream % 3)
            .parse::<AttributeName>()
            .expect("a valid attribute name"),
        attribute_type,
        dataset_id: (stream >= 3).then(|| uri(&format!("urn:ngsi-ld:Dataset:{stream}"))),
        value,
        observed_at: Some(instant),
        recorded_at: instant,
        created_at: Some(instant),
        modified_at: Some(instant),
        instance: EvolutionInstance::Attribute(InstanceIdentity::Verbatim(uri(&format!("urn:ngsi-ld:Instance:{entity}-{stream}-{ordinal}")))),
        metadata: None,
        stream_extent: extent,
    }
}

/// The rows a store reads of each stream of vehicle `entity` to the stream's
/// own edge, ordered as it hands them over: by attribute, then on the axis.
fn page_rows(entity: usize, streams: &[Vec<i64>], counting: PageCounting, interval: TimeInterval) -> Vec<TemporalHistoryRow> {
    let mut rows: Vec<TemporalHistoryRow> = streams
        .iter()
        .enumerate()
        .flat_map(|(stream, offsets)| {
            let walked = counting.walked(offsets.iter().map(|offset| minute(*offset)).filter(|instant| interval.holds(*instant)));
            let (kept, extent): (Vec<DateTime<Utc>>, StreamExtent) = match counting.edge(&walked) {
                Some((edge, StreamExtent::Cut)) => (
                    walked.into_iter().filter(|instant| counting.direction.holds(edge, *instant)).collect(),
                    StreamExtent::Cut,
                ),
                Some((_, StreamExtent::Whole)) | None => (walked, StreamExtent::Whole),
            };
            kept.into_iter()
                .enumerate()
                .map(move |(ordinal, instant)| row(entity, stream, ordinal, instant, extent))
        })
        .collect();
    rows.sort_by(|left, right| (left.attribute_name.as_str(), left.observed_at).cmp(&(right.attribute_name.as_str(), right.observed_at)));
    rows
}

/// The edge group a refusal names; any other error fails the test.
fn refused_group(error: &TemporalError) -> u64 {
    let TemporalError::TooManyResults { matched, .. } = error else {
        panic!("only an edge group above the bound refuses the page: {error:?}");
    };
    *matched
}

fn document(history: TemporalHistory) -> TemporalDocument {
    match history {
        TemporalHistory::Instances(document) => document,
        TemporalHistory::Aggregates(_) => panic!("an instance page renders instances"),
    }
}

/// The page of `pages` read whole: cut at the cut its rows settle, every
/// Entity rendered at it, and the range spanning what the Entities it
/// answers with carry.
fn read_whole(service: &TemporalService, compiled: &CompiledTemporalQuery, pages: Vec<EntityHistoryPage>) -> Answer {
    let cut = match service.common_page_cut(compiled, &pages) {
        Ok(cut) => cut,
        Err(error) => return Answer::Refused(refused_group(&error)),
    };
    let emptied = EmptiedEntity::of(compiled);
    let mut entities = Vec::new();
    let mut span: Option<(DateTime<Utc>, DateTime<Utc>)> = None;
    for page in pages {
        let rendered = render_history_page(page, &[], compiled, cut).expect("a generated page renders");
        if !answers(&rendered, emptied) {
            continue;
        }
        if let Some((least, most)) = rendered.time_range {
            span = Some(span.map_or((least, most), |(held_least, held_most)| (held_least.min(least), held_most.max(most))));
        }
        entities.push(document(rendered.history));
    }
    Answer::Answered(cut.map(|cut| cut.range(compiled.window.interval, span)), entities)
}

/// The page of `entity_ids` answered one Entity at a time from `broker`.
async fn streamed(service: &TemporalService, broker: &StubBroker, compiled: CompiledTemporalQuery, entity_ids: Vec<Identifier>, page: DirectedPage) -> Answer {
    let target = live_target();
    let scope: TemporalReadScope<'_> = broker.read_scope(&target, ScopeReach::Every).await.expect("a readable scope");
    let selected = SelectedPage {
        rendered_merged: Vec::new(),
        entity_ids,
        entity_types: HashMap::new(),
        total_count: None,
        reach: PageReach::Exhausted,
    };
    let mut streamed = match service.open_cut_page(&scope, compiled, selected, page).await {
        Ok(streamed) => streamed,
        Err(error) => return Answer::Refused(refused_group(&error)),
    };
    let range = streamed.range();
    let mut entities = Vec::new();
    while let Some(history) = streamed.next_entity().await.expect("a readable page") {
        entities.push(document(history));
    }
    Answer::Answered(range, entities)
}

/// One generated page: its Entities' streams of minutes, the window, the
/// direction and size of the page, and the edge group bound.
#[derive(Debug, Clone)]
struct GeneratedPage {
    /// The minutes of each stream of each Entity.
    minutes: Vec<Vec<Vec<i64>>>,
    /// The window the query reads.
    interval: TimeInterval,
    /// The page walking every stream.
    page: InstancePage,
    /// `temporal.query.max_edge_group`.
    bound: u32,
}

fn answers_alike(generated: GeneratedPage) -> (Answer, Answer) {
    let GeneratedPage {
        minutes,
        interval,
        page,
        bound,
    } = generated;
    let directed = page.directed().expect("a page walking every stream");
    let counting = PageCounting::new(directed, interval);
    let entity_ids: Vec<Identifier> = (0..minutes.len()).map(vehicle).collect();
    let pages: Vec<EntityHistoryPage> = minutes
        .iter()
        .enumerate()
        .map(|(entity, streams)| EntityHistoryPage {
            entity_id: vehicle(entity),
            rows: page_rows(entity, streams, counting, interval),
            unread: Vec::new(),
        })
        .collect();
    let broker = Arc::new(
        pages
            .iter()
            .fold(StubBroker::new([]), |broker, page| broker.paging(page.entity_id.clone(), page.rows.clone())),
    );
    let defaults = limits();
    let service = service_reading_under(
        Arc::clone(&broker) as Arc<dyn TemporalHistoryReader>,
        TemporalServiceLimits {
            instance_limits: TemporalInstanceLimits {
                edge_group: bound,
                ..defaults.instance_limits
            },
            ..defaults
        },
    );
    let compiled = compiled(page, interval);
    let whole = read_whole(&service, &compiled, pages);
    let runtime = Builder::new_current_thread().build().expect("a test runtime");
    let streamed = runtime.block_on(streamed(&service, &broker, compiled, entity_ids, directed));
    (streamed, whole)
}

prop_compose! {
    /// A page of 1 to 4 Entities of 1 to 5 streams of up to 250 instances
    /// over 81 minutes, many sharing an instant, under every relation, both
    /// directions, pages of 1 to 100 and a bound up to 60 above the page.
    fn generated_page()(
        backward in any::<bool>(),
        relation in 0..4_u8,
        lower in 0..=20_i64,
        upper in 40..=80_i64,
        size in 1..=100_u32,
        headroom in 0..=60_u32,
        beyond in 1..=300_u32,
        minutes in vec(vec(vec(0..=80_i64, 0..=250), 1..=5), 1..=4),
    ) -> GeneratedPage {
        let page = if backward {
            InstancePage::Backward {
                size,
                requested: NonZeroU32::new(size + beyond).expect("a positive lastN"),
            }
        } else {
            InstancePage::Forward { size }
        };
        GeneratedPage {
            minutes,
            interval: interval(relation, lower, upper),
            page,
            bound: size + headroom,
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn a_page_answered_at_its_edges_cut_answers_as_the_page_read_whole(generated in generated_page()) {
        let (streamed, whole) = answers_alike(generated);
        prop_assert_eq!(streamed, whole);
    }
}

/// Vehicle 0 runs past its page of 3 at 01:03 and vehicle 1 holds every
/// instance beyond it, so the cut empties vehicle 1's `s0` and `s1`, which
/// still answer as attributes with no instance in their families.
#[test]
fn an_entity_the_cut_empties_answers_as_the_page_read_whole() {
    let generated = GeneratedPage {
        minutes: vec![vec![vec![1, 2, 3, 4]], vec![vec![10, 11], vec![12]]],
        interval: TimeInterval::Unbounded,
        page: InstancePage::Forward { size: 3 },
        bound: 10,
    };
    let (streamed, whole) = answers_alike(generated);
    pretty_assertions::assert_eq!(streamed, whole);
    let Answer::Answered(Some(range), entities) = streamed else {
        panic!("the page is cut and answered");
    };
    pretty_assertions::assert_eq!(range.observed, Some((minute(1), minute(3))));
    pretty_assertions::assert_eq!(entities.len(), 2);
    pretty_assertions::assert_eq!(entities[1].emptied().len(), 2);
}

/// Backwards a page of 2 over a `lastN` of 9: vehicle 0 is cut at 01:03, so
/// vehicle 1's `s0` keeps its one instance at 01:05 and is owed 8 more.
#[test]
fn a_backward_page_owes_its_sparsest_stream_as_the_page_read_whole() {
    let generated = GeneratedPage {
        minutes: vec![vec![vec![1, 2, 3, 4]], vec![vec![1, 5]]],
        interval: TimeInterval::Unbounded,
        page: InstancePage::Backward {
            size: 2,
            requested: NonZeroU32::new(9).expect("a positive lastN"),
        },
        bound: 10,
    };
    let (streamed, whole) = answers_alike(generated);
    pretty_assertions::assert_eq!(streamed, whole);
    let Answer::Answered(Some(range), _) = streamed else {
        panic!("the page is cut and answered");
    };
    pretty_assertions::assert_eq!(range.next.and_then(|next| next.last_n), NonZeroU32::new(8));
    assert!(matches!(range.direction, PageDirection::Backward { .. }));
}
