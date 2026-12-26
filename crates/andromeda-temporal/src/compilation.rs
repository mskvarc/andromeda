//! Temporal query compilation policy.

use crate::{error::TemporalError, instance_limits::TemporalInstanceLimits, query_reading::QueryReading, service::TemporalService};
use andromeda_jsonld::{context_spec::ContextSpec, engine::term_lookup::PreparedTermContext, term_expansion::ContextualExpander};
use andromeda_ngsi_ld_entity::member_role::MemberRole;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, temporal_format::TemporalFormat, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    entity_constraint_expansion::expand_entity_constraints,
    entity_selection::{ConsideredEntities, EntitySelection},
    filter::{
        compilation::{FilterOptIns, compile_q_filter},
        compiled_filter::CompiledFilter,
        expansion::expand_value_path,
        json_key_attributes::JsonKeyAttributes,
        language_matching::LanguageMatching,
        nested_names::NestedNames,
        value_path::ValuePath,
    },
    geo::{compilation as geo_compile, compiled_geo_query::CompiledGeoQuery},
    name_stage::{Expanded, Written},
    projection::{
        attrs_selection::{AttrsAdmission, expand_attrs_admitted},
        expanded_projection::ExpandedProjection,
        expansion::expand_projection,
        projected_members::ProjectedMembers,
    },
    query_error::QueryError,
    temporal::{
        aggregation_period::AggregationPeriod,
        compiled::CompiledTemporalQuery,
        grouping::{
            aggregation_grouping::AggregationGrouping,
            compiled_grouping::{CompiledGroupKey, CompiledGrouping, ValueKey},
            grouping_error::GroupingError,
            grouping_term::GroupingTerm,
        },
        instance_page::InstancePage,
        instance_selection::InstanceSelection,
        ordering::TemporalEntityOrdering,
        period_budget::PeriodBudget,
        representation::Representation,
    },
    term_expander::TermExpander,
};
use andromeda_ngsi_ld_request::{
    error::ParameterError,
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest},
};
use iri_rs::IriBuf;
use std::num::NonZeroU32;

impl TemporalService {
    /// Expand and compile admitted temporal query parameters as `reading` reads
    /// them: their terms expanded under its JSON-LD context and the target
    /// languages of `q` and `aggrGroupBy` matched under its level.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a selector, `q` filter, geo
    /// selection or projection term is not well formed, when the
    /// `timerel` / `timeAt` / `endTimeAt` triple does not describe an interval
    /// (clause 5.7.4.4), or when the ordering names something clause 5.7.4.3
    /// does not admit, [`TemporalError::Request`] when a query parameter
    /// cannot be interpreted, and [`TemporalError::JsonLd`] when a term cannot
    /// be expanded against the context.
    pub async fn compile_temporal_query(
        &self,
        params: &AdmittedTemporalRequest,
        reading: QueryReading<'_>,
        attrs_admission: AttrsAdmission,
    ) -> Result<CompiledTemporalQuery, TemporalError> {
        let QueryReading { context, language_targeting } = reading;
        let prepared_context = self.engine().prepare_term_context(context);
        let expander = ContextualExpander::new(self.engine(), &prepared_context);
        // Clause 5.2.33: a POST temporal query body's `entities[]` is a union of
        // selectors, compiled by the same helper the entity path uses so the two
        // cannot disagree on what a selection means.
        let selectors = expand_entity_constraints(&params.selectors(), &expander).await?;

        let attr_filter = expand_attrs_admitted(params.attrs.as_deref().unwrap_or_default(), attrs_admission, &expander).await?;
        let projection = compile_projection(params, &expander).await?;

        let dataset_id_filter = params
            .dataset_id
            .as_deref()
            // The compiled query owns its selectors independently of the reusable request parameters.
            .map_or_default(ToOwned::to_owned);

        let opt_ins = FilterOptIns::expanded(params.json_keys.as_deref(), params.expand_values.as_deref(), &expander).await?;
        let q = match params.filter() {
            Some(filter) => Some(CompiledFilter::new(
                compile_q_filter(filter, &opt_ins, &expander).await?,
                language_targeting.matching(),
            )),
            None => None,
        };
        let geo = self.compile_geo_query(params, &prepared_context).await?;

        let format = params.parse_format()?;
        let grouping = compile_grouping(params, format, &opt_ins.json_keys, language_targeting.matching(), &expander).await?;
        let representation = compile_representation(params, format, grouping);

        Ok(CompiledTemporalQuery::builder()
            .entities(
                EntitySelection::builder()
                    .selectors(selectors)
                    .q(q)
                    .geo(geo)
                    // clone: the compiled selection outlives the borrowed request, which may be reused.
                    .scope_q(params.scope_q.clone())
                    // Clause 5.5.14: a request narrowed to an empty identifier
                    // set considers no entity, which the selectors' identifier
                    // lists cannot say on their own.
                    .considered(ConsideredEntities::of_request(params.id.as_deref()))
                    // Clause 5.7.4.5: an entity the projection reduces to no
                    // member is not selected, so it is left out before the page.
                    .projected_members(ProjectedMembers::of(&projection))
                    .build(),
            )
            .window(params.window()?)
            .continued(params.continued())
            .instances(
                InstanceSelection::builder()
                    .attr_filter(attr_filter)
                    .dataset_id_filter(dataset_id_filter)
                    .page(self.instance_page(params.last_n, &representation))
                    // clone: the compiled selection outlives the borrowed request, which may be reused.
                    .owed(params.page_last_n.clone().filter(|_| params.last_n.is_some()))
                    .build(),
            )
            .representation(representation)
            .projection(projection)
            // Clause 5.7.4.5: "If Entity ordering is specified (see clause
            // 4.23), then the JSON-LD array returned shall be ordered according
            // to the member names specified." The ordering needs no context
            // expansion: clause 5.7.4.3 confines it to the `id` member, which
            // names no term.
            .ordering(TemporalEntityOrdering::of_parameters(&params.ordering).map_err(QueryError::from)?)
            .build())
    }

    /// The page a read of `last_n` in `representation` keeps of every attribute
    /// stream.
    pub(crate) const fn instance_page(&self, last_n: Option<NonZeroU32>, representation: &Representation) -> InstancePage {
        compile_instance_page(last_n, representation.format, representation.aggr_period_duration, self.limits.instance_limits)
    }

    /// Expand a request's `attrs` names against `context`, as `admission` reads
    /// them.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a name names a member `admission`
    /// refuses, and [`TemporalError::JsonLd`] when a name cannot be expanded
    /// against the context.
    pub async fn expand_attribute_names(
        &self,
        names: &[AttributeName],
        context: &ContextSpec,
        admission: AttrsAdmission,
    ) -> Result<Vec<IriBuf>, TemporalError> {
        let prepared_context = self.engine().prepare_term_context(context);
        Ok(expand_attrs_admitted(names, admission, &ContextualExpander::new(self.engine(), &prepared_context)).await?)
    }

    /// Expand the request's clause 4.21 `pick` / `omit` projection against one
    /// JSON-LD context, which narrows the members a response writes of every
    /// entity (clause 5.7.3.5).
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError::Query`] when a projection term is not well
    /// formed, and [`TemporalError::JsonLd`] when a term cannot be expanded
    /// against `context`.
    pub async fn request_projection(&self, params: &TemporalQueryParameters, context: &ContextSpec) -> Result<ExpandedProjection, TemporalError> {
        let prepared_context = self.engine().prepare_term_context(context);
        compile_projection(params, &ContextualExpander::new(self.engine(), &prepared_context)).await
    }

    /// Compile the optional temporal geo selection through the prepared request context.
    ///
    /// A reference geometry holding more positions than the broker resolves
    /// makes the query the `TooComplexQuery` of clause 5.5.6.
    async fn compile_geo_query(&self, params: &TemporalQueryParameters, context: &PreparedTermContext) -> Result<Option<CompiledGeoQuery>, TemporalError> {
        Ok(geo_compile::compile_geo_query(params.geo.0.as_ref(), &ContextualExpander::new(self.engine(), context), self.geo_admission()).await?)
    }
}

/// Resolve `lastN` against the broker's page sizes (clause 6.3.10).
///
/// A read without `lastN` is the forward default page; a `lastN` within the
/// maximum is answered in full; and one above it is narrowed to the maximum and
/// paged backwards, the `Content-Range` still reporting the requested number.
///
/// An aggregated representation pages by whole periods instead (clause
/// 4.5.19), at most the maximum of them and the instance budget per attribute,
/// forwards without `lastN` and backwards with one above the maximum. `lastN`
/// keeps its meaning of Table 5.2.21-1, the last n instances per attribute,
/// so the periods aggregate those alone, and a `lastN` within the maximum
/// yields at most that many periods and is answered in full. An aggregation
/// over the whole time range is one period (clause 4.5.19.1) and is never
/// paged.
const fn compile_instance_page(
    last_n: Option<NonZeroU32>,
    format: TemporalFormat,
    period: Option<AggregationPeriod>,
    limits: TemporalInstanceLimits,
) -> InstancePage {
    let budget = PeriodBudget {
        periods: limits.maximum,
        instances: limits.aggregation_instances,
    };
    match (format.is_aggregated(), period, last_n) {
        (true, None, None) => InstancePage::Whole,
        (true, Some(_), None) => InstancePage::Periods { budget },
        (false, _, None) => InstancePage::Forward { size: limits.default_page },
        (true, Some(_), Some(requested)) if requested.get() > limits.maximum => InstancePage::PeriodsBackward { budget, requested },
        (false, _, Some(requested)) if requested.get() > limits.maximum => InstancePage::Backward {
            size: limits.maximum,
            requested,
        },
        (_, _, Some(n)) => InstancePage::LastN { n },
    }
}

/// Compile the clause 4.5.19 response shape: output format, aggregation
/// methods and period, the extension grouping, and whether system attributes
/// survive.
fn compile_representation(params: &TemporalQueryParameters, format: TemporalFormat, grouping: Option<CompiledGrouping>) -> Representation {
    // Tables 6.18.3.2-1 and 6.19.3.1-1 apply the aggregation parameters to
    // aggregated values only; a winning non-aggregated format ignores them
    // even when `options` names `aggregatedValues`.
    let aggregation = format.is_aggregated();
    Representation::builder()
        .format(format)
        // clone: the compiled representation outlives the borrowed request, which may be reused.
        .aggr_methods(params.aggr_methods.clone().filter(|_| aggregation).unwrap_or_default())
        .aggr_period_duration(params.aggr_period_duration.filter(|_| aggregation))
        .grouping(grouping)
        .sys_attrs(params.sys_attrs())
        .build()
}

/// Parse and expand the `aggrGroupBy` grouping (an Andromeda extension).
///
/// Value-path keys are expanded against the request context so they match the
/// stored attribute IRIs, exactly as `attrs` and `q` are, and the members under
/// an attribute the request declared in `jsonKeys` stay literal object keys as
/// in `q`; member and bucket keys carry no term to expand. A target language
/// selects languageMap keys by `matching`, as one of `q` does.
///
/// # Errors
///
/// Returns [`TemporalError::Request`] carrying
/// [`ParameterError::AggrGroupByInvalid`] when `aggrGroupBy` is not a well-formed
/// grouping (the request seam validated it already, so this is the re-parse the
/// compiled query is built from), a key starts at a member that is no attribute
/// or a key ends on a member that names no group, and [`TemporalError::Query`] when a value-path key cannot be expanded.
async fn compile_grouping(
    params: &TemporalQueryParameters,
    format: TemporalFormat,
    json_keys: &JsonKeyAttributes,
    matching: LanguageMatching,
    expander: &impl TermExpander,
) -> Result<Option<CompiledGrouping>, TemporalError> {
    let (true, Some(raw)) = (format.is_grouped(), params.aggr_group_by.as_deref()) else {
        return Ok(None);
    };
    let refused = |error| TemporalError::Request(ParameterError::AggrGroupByInvalid(error));
    let grouping = raw.parse::<AggregationGrouping>().map_err(refused)?;
    let mut keys = Vec::with_capacity(grouping.terms().len());
    for term in grouping.0 {
        keys.push(match term {
            GroupingTerm::Member(member) => CompiledGroupKey::Member(member),
            GroupingTerm::Bucket(bucket) => CompiledGroupKey::Bucket(bucket),
            GroupingTerm::Value(written) => {
                // clone: expansion rewrites the path it is given, and a refusal names the written one
                let path = expand_value_path(written.clone(), NestedNames::Terms(json_keys), expander).await?;
                let written = starting_at_an_attribute(written, &path).map_err(refused)?;
                CompiledGroupKey::Value(Box::new(ValueKey::new(written, &path, matching).map_err(refused)?))
            }
        });
    }
    Ok(Some(CompiledGrouping::new(keys)))
}

/// `written`, a key the request `@context` expands to `path`, when it starts at
/// an attribute.
///
/// Expansion alone tells what an IRI or an alias of the `@context` names. The
/// members NGSI-LD defines are none of them attributes (clause 4.5.1), so no
/// entity holds a value under such a key.
///
/// # Errors
///
/// Returns [`GroupingError::TimeKeyWithoutBucket`] for a Temporal Property on
/// its own, and [`GroupingError::ReservedKey`] for any other path starting at a
/// member NGSI-LD defines.
fn starting_at_an_attribute(written: ValuePath<Written>, path: &ValuePath<Expanded>) -> Result<ValuePath<Written>, GroupingError> {
    let timeproperty = match MemberRole::of(path.attribute.as_str()) {
        MemberRole::Attribute | MemberRole::Lang => return Ok(written),
        MemberRole::ObservedAt => Some(TimeProp::Observed),
        MemberRole::CreatedAt => Some(TimeProp::Created),
        MemberRole::ModifiedAt => Some(TimeProp::Modified),
        MemberRole::DeletedAt => Some(TimeProp::Deleted),
        MemberRole::Scope
        | MemberRole::ExpiresAt
        | MemberRole::Carrier(_)
        | MemberRole::DatasetId
        | MemberRole::InstanceId
        | MemberRole::UnitCode
        | MemberRole::ValueType
        | MemberRole::ObjectType
        | MemberRole::Seal(_)
        | MemberRole::OutputOnly => None,
    };
    let key = Box::new(written);
    Err(match timeproperty.filter(|_| path.is_simple()) {
        Some(timeproperty) => GroupingError::TimeKeyWithoutBucket { key, timeproperty },
        None => GroupingError::ReservedKey(key),
    })
}

/// Expand `pick` / `omit` into a compiled clause 4.21 [`ExpandedProjection`].
///
/// Kept apart from the rest of [`TemporalService::compile_temporal_query`] so
/// the clause 4.5.23 join traversal (`crate::linked`) can expand the *root*
/// request's projection on its own, against its own freshly prepared
/// expander, without compiling the unrelated selection, window and
/// representation the traversal never reads.
pub(crate) async fn compile_projection(params: &TemporalQueryParameters, expander: &impl TermExpander) -> Result<ExpandedProjection, TemporalError> {
    Ok(expand_projection(params.pick.as_deref().unwrap_or_default(), params.omit.as_deref().unwrap_or_default(), expander).await?)
}

#[cfg(test)]
mod tests {
    use crate::{
        compilation::{compile_grouping, compile_instance_page, compile_representation},
        error::TemporalError,
        instance_limits::TemporalInstanceLimits,
        query_reading::QueryReading,
        stub_broker::{StubBroker, admitted, service},
    };
    use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine, term_expansion::ContextualExpander};
    use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        filter::{expansion::expand_json_keys, language_matching::LanguageMatching, language_targeting::LanguageTargeting, reading::terminal::Terminal},
        projection::attrs_selection::AttrsAdmission,
        query_identity::{IdentifierScope, QueryIdentity},
        temporal::{
            aggregation_period::AggregationPeriod,
            grouping::{compiled_grouping::CompiledGrouping, grouping_error::GroupingError},
            instance_page::InstancePage,
            period_budget::PeriodBudget,
            window::TimeInterval,
        },
    };
    use andromeda_ngsi_ld_request::{error::ParameterError, query::temporal::TemporalQueryParameters};
    use pct::form;
    use std::num::{NonZeroU32, NonZeroU64};

    /// Clause 5.7.4.4: a page over the rest of the window reads its instances alone,
    /// and its filters the interval the query was asked with.
    #[tokio::test]
    async fn a_page_over_the_rest_of_the_window_is_filtered_over_all_of_it() {
        let after = |instant: &str| TimeInterval::After(instant.parse().expect("a valid instant"));
        let written = "type=Vehicle&timerel=after&timeAt=2024-01-01T00:00:00Z&q=speed%3E5";
        let mut params = admitted(form::from_str::<TemporalQueryParameters>(written).expect("a valid temporal query"));
        params.read_on_over(after("2024-02-01T00:00:00Z"));
        let context = ContextSpec::none();
        let reading = QueryReading {
            context: &context,
            language_targeting: LanguageTargeting::Specification,
        };
        let service = service(StubBroker::new([]));
        let compiled = service
            .compile_temporal_query(&params, reading, AttrsAdmission::ReifiedScopeAdmitted)
            .await
            .expect("the query compiles");
        assert_eq!(compiled.window.interval, after("2024-02-01T00:00:00Z"));
        assert_eq!(compiled.filtered_interval(), after("2024-01-01T00:00:00Z"));
    }

    /// `aggrGroupBy=<raw>` compiled under the core context, with `jsonKeys`
    /// naming `declared`.
    async fn grouping(raw: &str, declared: &str) -> Result<CompiledGrouping, TemporalError> {
        let engine = JsonLdEngine::builder().allow_remote(false).build().expect("build engine");
        let context = engine.prepare_term_context(&ContextSpec::core_only());
        let expander = ContextualExpander::new(&engine, &context);
        let params = TemporalQueryParameters {
            aggr_group_by: Some(raw.to_owned()),
            json_keys: Some(vec![declared.parse().expect("valid attribute name")]),
            ..TemporalQueryParameters::default()
        };
        let json_keys = expand_json_keys(params.json_keys.as_deref(), &expander).await.expect("jsonKeys expands");
        let compiled = compile_grouping(&params, TemporalFormat::GroupedValues, &json_keys, LanguageMatching::TagEquality, &expander).await?;
        Ok(compiled.expect("a grouped read groups"))
    }

    /// The member names `aggrGroupBy=parkingTickets[value]` addresses once
    /// compiled under the core context, with `jsonKeys` naming `declared`.
    async fn grouped_members(declared: &str) -> Vec<String> {
        let grouping = grouping("parkingTickets[value]", declared).await.expect("the grouping compiles");
        let key = grouping.value_keys().next().expect("the term groups by a value path");
        let (Terminal::ByFamily { members, .. } | Terminal::Members(members)) = key.reading.terminal() else {
            panic!("the path addresses a member: {key:?}");
        };
        members.addressed.iter().map(|name| name.as_str().to_owned()).collect()
    }

    /// The identity record of a temporal query naming `attrs`, compiled as
    /// every temporal read compiles one.
    async fn identity_naming(attrs: &[&str]) -> Vec<u8> {
        let params = admitted(TemporalQueryParameters {
            attrs: Some(attrs.iter().map(|name| name.parse().expect("valid attribute name")).collect()),
            ..TemporalQueryParameters::default()
        });
        let context = ContextSpec::core_only();
        let reading = QueryReading {
            context: &context,
            language_targeting: LanguageTargeting::Specification,
        };
        let compiled = service(StubBroker::new([]))
            .compile_temporal_query(&params, reading, AttrsAdmission::ReifiedScopeAdmitted)
            .await
            .expect("the query compiles");
        QueryIdentity::of_temporal(&compiled, None, IdentifierScope::Excepted)
            .record()
            .expect("a writable identity")
    }

    /// Clause 5.7.4.4 step S1 selects Entities by the Attributes `attrs`
    /// names, so the compiled query carries them where its identity reads
    /// them: another list is another identity, and the same list in another
    /// order is the same one.
    #[tokio::test]
    async fn the_identity_of_a_compiled_temporal_query_carries_its_attrs() {
        let speed_and_brand = identity_naming(&["speed", "brand"]).await;
        pretty_assertions::assert_eq!(speed_and_brand, identity_naming(&["brand", "speed"]).await);
        assert_ne!(speed_and_brand, identity_naming(&["speed"]).await);
        assert_ne!(speed_and_brand, identity_naming(&[]).await);
    }

    /// Clause 4.9 EXAMPLE 11: under a `jsonKeys` attribute `value` is the
    /// literal object key, not the core context's `ngsi-ld:hasValue`, for a
    /// grouping path as for a `q` one.
    #[tokio::test]
    async fn a_grouping_member_under_a_declared_json_key_stays_the_literal_key() {
        pretty_assertions::assert_eq!(grouped_members("parkingTickets").await, vec!["value"]);
    }

    #[tokio::test]
    async fn a_grouping_member_under_an_undeclared_attribute_expands() {
        pretty_assertions::assert_eq!(grouped_members("other").await, vec!["https://uri.etsi.org/ngsi-ld/hasValue"]);
    }

    /// An identifier each instance has for itself names no group, and the
    /// refusal names the key as the client wrote it.
    #[tokio::test]
    async fn a_key_ending_on_the_instance_id_is_refused_by_the_name_it_was_written_as() {
        let error = grouping("zone,speed.instanceId", "other").await.expect_err("no key");
        assert!(
            matches!(&error, TemporalError::Request(ParameterError::AggrGroupByInvalid(GroupingError::InstanceIdKey(key))) if key.to_string() == "speed.instanceId"),
            "{error:?}"
        );
    }

    /// Clause 4.5.1: a member the Core `@context` defines is no attribute,
    /// however the key spells it, so a Temporal Property asks for its bucket and
    /// any other is refused as what it is. Below an attribute it stays a member.
    #[tokio::test]
    async fn a_key_starting_at_a_member_ngsi_ld_defines_is_refused_however_it_is_spelled() {
        for (raw, named) in [
            ("\"https://uri.etsi.org/ngsi-ld/observedAt\"", TimeProp::Observed),
            ("\"https://uri.etsi.org/ngsi-ld/deletedAt\"", TimeProp::Deleted),
        ] {
            let error = grouping(raw, "other").await.expect_err("no attribute");
            assert!(
                matches!(&error, TemporalError::Request(ParameterError::AggrGroupByInvalid(GroupingError::TimeKeyWithoutBucket { key, timeproperty })) if *timeproperty == named && key.to_string() == raw),
                "{raw}: {error:?}"
            );
        }
        for raw in ["expiresAt", "instanceId", "value", "datasetId.zone", "observedAt.zone", "observedAt[zone]"] {
            let error = grouping(raw, "other").await.expect_err("no attribute");
            assert!(
                matches!(&error, TemporalError::Request(ParameterError::AggrGroupByInvalid(GroupingError::ReservedKey(key))) if key.to_string() == raw),
                "{raw}: {error:?}"
            );
        }
        assert!(grouping("zone.observedAt", "other").await.is_ok());
    }

    /// Tables 6.18.3.2-1 and 6.19.3.1-1: a winning non-aggregated format leaves
    /// the aggregation parameters out of the compiled representation, and a
    /// winning aggregated one keeps them.
    #[test]
    fn the_aggregation_parameters_compile_only_under_an_aggregated_format() {
        let params = TemporalQueryParameters {
            aggr_methods: Some(vec![AggrMethod::Sum]),
            aggr_period_duration: hourly(),
            ..TemporalQueryParameters::default()
        };
        let ignored = compile_representation(&params, TemporalFormat::TemporalValues, None);
        pretty_assertions::assert_eq!((ignored.aggr_methods, ignored.aggr_period_duration), (Vec::new(), None));
        let kept = compile_representation(&params, TemporalFormat::AggregatedValues, None);
        pretty_assertions::assert_eq!(kept.aggr_methods, vec![AggrMethod::Sum]);
        assert!(kept.aggr_period_duration.is_some());
    }

    /// `n` as a client `lastN`.
    fn count(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).expect("a positive count")
    }

    const LIMITS: TemporalInstanceLimits = TemporalInstanceLimits {
        default_page: 100,
        maximum: 1000,
        edge_group: 100_000,
        aggregation_instances: NonZeroU64::MIN.saturating_add(49_999),
    };

    /// The budget of an aggregated page under [`LIMITS`]: the maximum in
    /// periods, and the instance budget.
    fn budget() -> PeriodBudget {
        PeriodBudget {
            periods: 1000,
            instances: NonZeroU64::new(50_000).expect("a positive budget"),
        }
    }

    /// An hour, the period these aggregated reads bucket by.
    fn hourly() -> Option<AggregationPeriod> {
        AggregationPeriod::of_parameter("PT1H").expect("a valid period")
    }

    /// Clause 6.3.10: without `lastN` the read pages forwards, at the default
    /// page, rather than returning the most recent instances as an implicit
    /// `lastN`.
    #[test]
    fn a_read_without_last_n_is_a_forward_default_page() {
        pretty_assertions::assert_eq!(
            compile_instance_page(None, TemporalFormat::Normalized, None, LIMITS),
            InstancePage::Forward { size: 100 }
        );
        pretty_assertions::assert_eq!(
            compile_instance_page(None, TemporalFormat::TemporalValues, None, LIMITS),
            InstancePage::Forward { size: 100 }
        );
    }

    /// A `lastN` the maximum admits is the whole answer, the maximum included.
    #[test]
    fn a_last_n_within_the_maximum_is_answered_in_full() {
        for n in [1, 150, 1000].map(count) {
            pretty_assertions::assert_eq!(
                compile_instance_page(Some(n), TemporalFormat::Normalized, None, LIMITS),
                InstancePage::LastN { n }
            );
        }
    }

    /// A `lastN` above the maximum is narrowed and paged backwards, keeping the
    /// requested number for the `Content-Range` size.
    #[test]
    fn a_last_n_above_the_maximum_is_a_backward_page_of_the_maximum() {
        pretty_assertions::assert_eq!(
            compile_instance_page(Some(count(5000)), TemporalFormat::Normalized, None, LIMITS),
            InstancePage::Backward {
                size: 1000,
                requested: count(5000)
            }
        );
    }

    /// Clauses 4.5.19 and 6.3.10: a period is the element of the aggregated
    /// representation, so a read without `lastN` pages forwards by whole
    /// periods, at most the maximum of them and the instance budget per
    /// attribute, in the grouped format as in the standard one.
    #[test]
    fn an_aggregated_read_compiles_a_period_page() {
        for format in [TemporalFormat::AggregatedValues, TemporalFormat::GroupedValues] {
            pretty_assertions::assert_eq!(
                compile_instance_page(None, format, hourly(), LIMITS),
                InstancePage::Periods { budget: budget() },
                "{format:?}"
            );
        }
    }

    /// Table 5.2.21-1: `lastN` keeps the last n instances per attribute, which
    /// the periods then aggregate. Within the maximum they are at most that
    /// many periods and answered in full; above it the periods are paged
    /// backwards under the same budget, the `Content-Range` reporting the
    /// requested number.
    #[test]
    fn an_aggregated_read_with_last_n_narrows_its_instances() {
        for n in [1, 5, 1000].map(count) {
            pretty_assertions::assert_eq!(
                compile_instance_page(Some(n), TemporalFormat::AggregatedValues, hourly(), LIMITS),
                InstancePage::LastN { n }
            );
        }
        pretty_assertions::assert_eq!(
            compile_instance_page(Some(count(5000)), TemporalFormat::AggregatedValues, hourly(), LIMITS),
            InstancePage::PeriodsBackward {
                budget: budget(),
                requested: count(5000)
            }
        );
    }

    /// Clause 4.5.19.1: an aggregation over the whole time range is one
    /// period, so it is never paged, and a `lastN` of any size narrows the
    /// instances it aggregates.
    #[test]
    fn a_whole_range_aggregation_is_never_paged() {
        pretty_assertions::assert_eq!(compile_instance_page(None, TemporalFormat::AggregatedValues, None, LIMITS), InstancePage::Whole);
        for n in [5, 5000].map(count) {
            pretty_assertions::assert_eq!(
                compile_instance_page(Some(n), TemporalFormat::AggregatedValues, None, LIMITS),
                InstancePage::LastN { n }
            );
        }
    }
}
