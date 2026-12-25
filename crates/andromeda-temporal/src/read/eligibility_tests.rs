//! Whose instances decide the aggregation eligibility of a temporal read.

use crate::{
    append_intent::TemporalObservationIdentity,
    error::TemporalError,
    group_naming::GroupNaming,
    merged_instances::AnsweredInstances,
    merged_parts::MergedEntity,
    outcome::TemporalEntityIdOutcome,
    port::{
        history_reader::{
            HistoryStream,
            MergedAggregationOutcome,
            RecordedAttributeShape,
            RecordedValueKind,
            ShapeHolders,
            TemporalAggregationOutcome,
            TemporalHistoryReader,
        },
        paged_history::OpenedPagedHistory,
        read_scope::{ScopeReach, TemporalReadScope, UnrecordedHistory},
    },
    query_reading::QueryReading,
    stub_broker::{admitted, live_target, service_reading, uri},
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    attribute_type::AttributeType,
    entity_type_name::EntityTypeName,
    identifier::Identifier,
    temporal_format::TemporalFormat,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_model::temporal::TemporalHistoryRow;
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    filter::language_targeting::LanguageTargeting,
    page_window::PageWindow,
    projection::written_projection_term::WrittenProjectionTerm,
    split_filter::LeafTruths,
    temporal::{compiled::CompiledTemporalQuery, contributed_entities::ContributedEntities, instance_page::DirectedPage, source_answers::SourceAnswers},
};
use andromeda_ngsi_ld_request::{
    error::ParameterError,
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
    representation_parameter::WrittenValue,
};
use async_trait::async_trait;
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// The shapes of one Entity's instances inside the request, per attribute.
type EntityShapes = HashMap<AttributeName, HashSet<RecordedAttributeShape>>;

/// A history whose Entities each hold their instances inside the request in
/// the shapes `held` names, and every one of them anywhere in the branch.
struct ShapedReader {
    /// The shapes each Entity's instances inside the request carry.
    held: HashMap<Identifier, EntityShapes>,
    /// The Entities a query selects.
    selected: Vec<Identifier>,
    /// How many reads among the instances of a request ran.
    held_reads: AtomicUsize,
}

impl ShapedReader {
    /// A history of `held`, whose queries select `selected`.
    fn new(held: impl IntoIterator<Item = (Identifier, EntityShapes)>, selected: &[Identifier]) -> Arc<ShapedReader> {
        Arc::new(ShapedReader {
            held: held.into_iter().collect(),
            selected: selected.to_vec(),
            held_reads: AtomicUsize::new(0),
        })
    }

    /// The shapes the Entities `holders` yields carry that `wanted` keeps.
    fn union_of<'a>(
        &self,
        holders: impl IntoIterator<Item = &'a Identifier>,
        wanted: impl Fn(&AttributeName, &RecordedAttributeShape) -> bool,
    ) -> EntityShapes {
        let mut union = EntityShapes::new();
        for shapes in holders.into_iter().filter_map(|holder| self.held.get(holder)) {
            for (attribute, carried) in shapes {
                let kept: HashSet<RecordedAttributeShape> = carried.iter().copied().filter(|shape| wanted(attribute, shape)).collect();
                if !kept.is_empty() {
                    union.entry(attribute.clone()).or_default().extend(kept);
                }
            }
        }
        union
    }
}

#[async_trait]
impl TemporalHistoryReader for ShapedReader {
    async fn read_scope<'a>(&self, target: &'a ContextTarget, _reach: ScopeReach<'_>) -> Result<TemporalReadScope<'a>, TemporalError> {
        Ok(TemporalReadScope::new(target, UnrecordedHistory::Absent))
    }

    async fn entity_exists(&self, _scope: &TemporalReadScope<'_>, _entity_id: &Identifier) -> Result<bool, TemporalError> {
        Ok(false)
    }

    async fn entity_types(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<EntityTypeName>>, TemporalError> {
        Ok(HashMap::new())
    }

    async fn query_entity_ids(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _window: &PageWindow,
        _count: CountPolicy,
    ) -> Result<TemporalEntityIdOutcome, TemporalError> {
        Ok(TemporalEntityIdOutcome {
            entity_ids: Vec::new(),
            total: None,
        })
    }

    async fn filter_leaf_truths(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _entity_ids: &[Identifier],
        _replaced: &[TemporalObservationIdentity],
    ) -> Result<HashMap<Identifier, LeafTruths>, TemporalError> {
        panic!("no split query is read")
    }

    async fn in_effect_scope(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        panic!("no split query is read")
    }

    async fn window_relationship_instances(
        &self,
        _scope: &TemporalReadScope<'_>,
        _compiled: &CompiledTemporalQuery,
        _entity_ids: &[Identifier],
    ) -> Result<HashMap<Identifier, Vec<TemporalHistoryRow>>, TemporalError> {
        panic!("no split query is read")
    }

    async fn read_page_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
    ) -> Result<HistoryStream, TemporalError> {
        panic!("no instance history is read")
    }

    async fn open_paged_history(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
        _page: DirectedPage,
        _edge_group: u32,
    ) -> Result<OpenedPagedHistory, TemporalError> {
        panic!("no instance history is read")
    }

    async fn query_entities_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity_ids: &[Identifier],
        _compiled: &CompiledTemporalQuery,
        _naming: GroupNaming<'_>,
    ) -> Result<HashMap<Identifier, Result<TemporalAggregationOutcome, TemporalError>>, TemporalError> {
        panic!("no Entity is selected to aggregate")
    }

    async fn query_merged_entity_aggregation(
        &self,
        _scope: &TemporalReadScope<'_>,
        _entity: MergedEntity<'_>,
        _compiled: &CompiledTemporalQuery,
        _answered: AnsweredInstances,
        _naming: GroupNaming<'_>,
    ) -> Result<MergedAggregationOutcome, TemporalError> {
        panic!("no Entity is merged")
    }

    async fn recorded_attribute_shapes(&self, _scope: &TemporalReadScope<'_>, attributes: &[AttributeName]) -> Result<EntityShapes, TemporalError> {
        Ok(self.union_of(self.held.keys(), |attribute, _| attributes.contains(attribute)))
    }

    async fn held_attribute_shapes(
        &self,
        _scope: &TemporalReadScope<'_>,
        holders: ShapeHolders<'_>,
        _compiled: &CompiledTemporalQuery,
        shapes: &EntityShapes,
    ) -> Result<EntityShapes, TemporalError> {
        self.held_reads.fetch_add(1, Ordering::Relaxed);
        let holders: Vec<&Identifier> = match holders {
            ShapeHolders::Entity(entity_id) => vec![entity_id],
            ShapeHolders::Selected => self.selected.iter().collect(),
        };
        Ok(self.union_of(holders, |attribute, shape| shapes.get(attribute).is_some_and(|wanted| wanted.contains(shape))))
    }
}

fn load() -> AttributeName {
    "https://example.com/load".parse().expect("valid attribute name")
}

/// The one shape `kind` of a Property's value, held under `load`.
fn load_as(kind: RecordedValueKind) -> EntityShapes {
    HashMap::from([(
        load(),
        HashSet::from([RecordedAttributeShape {
            family: AttributeType::Property,
            value_kind: kind,
        }]),
    )])
}

/// `avg` of `load` over every instance after 2024.
fn average_load() -> AdmittedTemporalRequest {
    admitted(TemporalQueryParameters {
        timerel: Some(TimeRel::After),
        time_at: Some("2024-01-01T00:00:00Z".parse().expect("a valid instant")),
        format: Some(WrittenValue::Supported(TemporalFormat::AggregatedValues)),
        aggr_methods: Some(vec![AggrMethod::Avg]),
        attrs: Some(vec![load()]),
        ..TemporalQueryParameters::default()
    })
}

fn array_holder() -> Identifier {
    uri("urn:ngsi-ld:Truck:1")
}

fn string_holder() -> Identifier {
    uri("urn:ngsi-ld:Label:1")
}

/// One Entity holding `load` as JSON Arrays and another holding it as Strings.
fn two_holders(selected: &[Identifier]) -> Arc<ShapedReader> {
    ShapedReader::new(
        [
            (array_holder(), load_as(RecordedValueKind::Array)),
            (string_holder(), load_as(RecordedValueKind::String)),
        ],
        selected,
    )
}

/// Whether the error refuses `avg` of `load` as not eligible.
fn refuses_average_load(error: &TemporalError) -> bool {
    matches!(
        error,
        TemporalError::Request(ParameterError::AggregationIneligible {
            attribute,
            method: AggrMethod::Avg,
        }) if *attribute == load()
    )
}

/// `avg` over every instance after 2024, the attributes named by `pick` and
/// `omit` instead of `attrs`.
fn average_projected(pick: Option<AttributeName>, omit: Option<AttributeName>) -> AdmittedTemporalRequest {
    let terms = |name: Option<AttributeName>| name.map(|name| vec![WrittenProjectionTerm { name, linked: Vec::new() }]);
    let mut params = TemporalQueryParameters::clone(&average_load());
    params.attrs = None;
    params.pick = terms(pick);
    params.omit = terms(omit);
    admitted(params)
}

async fn query(reader: Arc<ShapedReader>) -> Result<(), TemporalError> {
    query_of(reader, &average_load(), ContributedEntities::default()).await
}

async fn query_of(reader: Arc<ShapedReader>, params: &AdmittedTemporalRequest, contributed: ContributedEntities) -> Result<(), TemporalError> {
    service_reading(reader)
        .query(
            &live_target(),
            params,
            &PageWindow::offset(20, 0),
            CountPolicy::Omit,
            QueryReading {
                context: &ContextSpec::core_only(),
                language_targeting: LanguageTargeting::Specification,
            },
            contributed,
        )
        .await
        .map(drop)
}

async fn retrieve(reader: Arc<ShapedReader>, entity_id: &Identifier) -> Result<(), TemporalError> {
    retrieve_of(reader, entity_id, &average_load()).await
}

async fn retrieve_of(reader: Arc<ShapedReader>, entity_id: &Identifier, params: &AdmittedTemporalRequest) -> Result<(), TemporalError> {
    retrieve_beside(reader, entity_id, params, SourceAnswers::Absent).await
}

async fn retrieve_beside(
    reader: Arc<ShapedReader>,
    entity_id: &Identifier,
    params: &AdmittedTemporalRequest,
    source_answers: SourceAnswers,
) -> Result<(), TemporalError> {
    service_reading(reader)
        .get(&live_target(), entity_id, params, &ContextSpec::core_only(), source_answers)
        .await
        .map(drop)
}

/// Table 4.5.19.1-1 defines `avg` over the sizes of JSON Arrays, and clause
/// 5.7.4.4 judges the requested Attributes of the selected Entities: a String
/// another Entity holds under the same name refuses nothing.
#[tokio::test]
async fn a_query_selecting_the_array_holder_is_aggregated_whatever_another_entity_holds() {
    let reader = two_holders(&[array_holder()]);
    query(Arc::clone(&reader)).await.expect("avg over arrays is eligible");
    assert_eq!(reader.held_reads.load(Ordering::Relaxed), 1);
}

/// Table 4.5.19.1-1 marks `avg` N/A for a JSON String.
#[tokio::test]
async fn a_query_selecting_the_string_holder_is_refused() {
    let error = query(two_holders(&[array_holder(), string_holder()]))
        .await
        .expect_err("avg over strings is not eligible");
    assert!(refuses_average_load(&error), "{error:?}");
}

/// A retrieval judges the one Entity it names, so it passes eligibility and
/// answers that the Entity has no Temporal Evolution here.
#[tokio::test]
async fn a_retrieval_of_the_array_holder_is_not_refused_for_another_entitys_strings() {
    let error = retrieve(two_holders(&[]), &array_holder()).await.expect_err("the double holds no Evolution");
    assert!(matches!(error, TemporalError::NotFound(_)), "{error:?}");
}

#[tokio::test]
async fn a_retrieval_of_the_string_holder_is_refused() {
    let error = retrieve(two_holders(&[]), &string_holder())
        .await
        .expect_err("avg over strings is not eligible");
    assert!(refuses_average_load(&error), "{error:?}");
}

/// Table 6.18.3.2-1 makes `attrs` a synonym for `pick`, so an attribute either
/// names is judged alike, on both operations.
#[tokio::test]
async fn an_attribute_a_pick_names_is_judged_as_one_attrs_names() {
    let picking = average_projected(Some(load()), None);
    let reader = || two_holders(&[string_holder()]);
    let error = query_of(reader(), &picking, ContributedEntities::default())
        .await
        .expect_err("avg over strings is not eligible");
    assert!(refuses_average_load(&error), "{error:?}");
    let error = retrieve_of(reader(), &string_holder(), &picking)
        .await
        .expect_err("avg over strings is not eligible");
    assert!(refuses_average_load(&error), "{error:?}");
}

/// Clause 5.7.4.4 judges "the requested Attributes": one an `omit` names, and
/// one a `pick` leaves out, is not requested.
#[tokio::test]
async fn an_attribute_the_projection_leaves_out_refuses_nothing() {
    let omitting = average_projected(None, Some(load()));
    query_of(two_holders(&[string_holder()]), &omitting, ContributedEntities::default())
        .await
        .expect("the omitted attribute is not judged");
    let picking = average_projected(Some("id".parse().expect("a valid name")), None);
    query_of(two_holders(&[string_holder()]), &picking, ContributedEntities::default())
        .await
        .expect("the attribute left out is not judged");
}

/// An attribute recorded nowhere here is refused when this broker holds the
/// whole answer, and left to the sources when one of them answered.
#[tokio::test]
async fn an_attribute_never_recorded_here_is_refused_only_without_a_source() {
    let unrecorded = || ShapedReader::new([], &[]);
    let error = query(unrecorded()).await.expect_err("nothing recorded the attribute");
    assert!(refuses_average_load(&error), "{error:?}");
    for asked in [
        ContributedEntities::none_beside([array_holder()]),
        ContributedEntities::none_beside([]).of_asked_sources(),
    ] {
        query_of(unrecorded(), &average_load(), asked).await.expect("a source may hold the attribute");
    }
}

/// Clause 5.5.14 fixes the Entities a follow-up considers. One left none
/// aggregates nothing, and no source is asked for it, so what no source was
/// asked about refuses nothing either.
#[tokio::test]
async fn a_query_considering_no_entity_is_not_refused_for_an_attribute_never_recorded_here() {
    let mut params = average_load();
    params.select_only(Vec::new());
    let reader = ShapedReader::new([], &[]);
    query_of(reader, &params, ContributedEntities::default()).await.expect("nothing is aggregated");
}

/// Clause 5.7.3.4 counts the last n instances of the merged Entity, so a String
/// among the last n held here refuses nothing once a source holds a part of the
/// Entity: the aggregation over the parts judges it. Without a `lastN` every
/// instance held here is one of the merged Entity's, and so it is where the
/// sources answered with no part.
#[tokio::test]
async fn a_retrieval_with_a_last_n_leaves_an_entity_a_source_answered_to_the_merge() {
    let last = |last_n: Option<NonZeroU32>| {
        let mut params = TemporalQueryParameters::clone(&average_load());
        params.last_n = last_n;
        admitted(params)
    };
    for (params, source_answers, refused) in [
        (last(Some(NonZeroU32::MIN)), SourceAnswers::Held, false),
        (last(Some(NonZeroU32::MIN)), SourceAnswers::Absent, true),
        (last(Some(NonZeroU32::MIN)), SourceAnswers::Silent, true),
        (last(None), SourceAnswers::Held, true),
    ] {
        let error = retrieve_beside(two_holders(&[]), &string_holder(), &params, source_answers)
            .await
            .expect_err("the double holds no Evolution");
        assert_eq!(refuses_average_load(&error), refused, "{source_answers:?} {:?}: {error:?}", params.last_n);
    }
}

/// When every shape the attribute holds anywhere admits the methods, no
/// instance of the request is looked at.
#[tokio::test]
async fn shapes_admitting_every_method_read_no_instance() {
    let reader = ShapedReader::new([(array_holder(), load_as(RecordedValueKind::Array))], &[array_holder()]);
    query(Arc::clone(&reader)).await.expect("avg over arrays is eligible");
    assert_eq!(reader.held_reads.load(Ordering::Relaxed), 0);
}
