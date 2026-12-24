//! What a temporal query has to satisfy before it runs (clauses 5.7.3.4, 5.7.4.4).
//!
//! The parameter set beside this one is what a request wrote; this is what the
//! specification makes of it: the representation it selects, the execution
//! scope it asked for, the narrowing inputs clause 5.7.4.4 counts, and the
//! constraints a retrieval and a query each have to meet.

use crate::{
    entity_map_lifetime::require_entity_map_for_lifetime,
    error::ParameterError,
    query::temporal::{TemporalQueryParameters, admitted::AdmittedTemporalRequest, operation::TemporalQueryOperation},
    query_narrowing::{AdmittedNarrowings, ExecutionScope, NarrowingInputs, require_narrowing, require_wildcard_locality},
    representation_parameter::{SelectedRepresentation, WrittenValue, resolve_representation, selected_representation},
};
use andromeda_linked_retrieval::{
    admission::{LinkedRequest, TemporalJoin, admit_request},
    filter_hops::FilterHops,
};
use andromeda_ngsi_ld_lexicon::{temporal_format::TemporalFormat, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    filter::{
        compilation::{FilterAdmission, admit_q_filter},
        language_targeting::LanguageTargeting,
    },
    projection::exclusivity::{Presence, ProjectionSelectors, check_projection_exclusivity},
    query_error::QueryError,
    temporal::{
        grouping::aggregation_grouping::AggregationGrouping,
        ordering::TemporalEntityOrdering,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::{join_mode::JoinMode, sys_attrs::SysAttrsInclusion};

impl TemporalQueryParameters {
    /// Returns whether the query should be local-only (no distributed forwarding).
    ///
    /// Per NGSI-LD Table 6.18.3.2-1, `type=*` implies `local=true` since wildcard
    /// type queries are undefined across federated sources.
    #[must_use]
    pub fn is_local(&self) -> bool {
        matches!(self.execution_scope(), ExecutionScope::Local)
    }

    /// The temporal property the window applies to, defaulting to `observedAt`
    /// (clause 4.8) when the request named none. The value was validated as a
    /// [`TimeProp`] at the query boundary.
    #[must_use]
    pub fn timeproperty_or_default(&self) -> TimeProp {
        self.timeproperty.unwrap_or_default()
    }

    /// The slice of the time axis the request reads and the time property it
    /// reads it on (clause 4.11).
    ///
    /// # Errors
    ///
    /// Returns the [`QueryError`] of [`TimeInterval::from_parts`] when the
    /// `timerel`, `timeAt` and `endTimeAt` group names no interval.
    pub fn window(&self) -> Result<TemporalWindow, QueryError> {
        Ok(TemporalWindow::builder()
            .interval(TimeInterval::from_parts(self.timerel, self.time_at, self.end_time_at)?)
            .timeproperty(self.timeproperty_or_default())
            .build())
    }

    /// Parses the temporal response format from `format` and `options` parameters.
    ///
    /// The `format` parameter takes precedence over `options`. Recognized values
    /// are `"temporalValues"` and `"aggregatedValues"`. Defaults to
    /// `TemporalFormat::Normalized`.
    ///
    /// # Errors
    ///
    /// Returns [`ParameterError::FormatInvalid`] or
    /// [`ParameterError::OptionsInvalid`] when either parameter carried a value
    /// Table 6.3.12-1 does not define (clause 6.3.20).
    pub fn parse_format(&self) -> Result<TemporalFormat, ParameterError> {
        resolve_representation(self.format.as_ref(), self.options.as_ref())
    }

    /// Whether the response carries the system-generated temporal attributes
    /// (clause 6.3.11 `options=sysAttrs`).
    ///
    /// Reads a supported `options` only, which `validate` has already required.
    #[must_use]
    pub fn sys_attrs(&self) -> SysAttrsInclusion {
        self.options
            .as_ref()
            .and_then(WrittenValue::if_supported)
            .map_or(SysAttrsInclusion::Strip, |options| options.sys_attrs)
    }

    /// The execution scope the request asked for (clause 5.5.13).
    #[must_use]
    pub fn execution_scope(&self) -> ExecutionScope {
        ExecutionScope::of(self.local, self.entity_type.as_ref(), &self.entity_selectors)
    }

    /// The clause 5.7.4.4 narrowing inputs this query carries.
    #[must_use]
    pub fn narrowing_inputs(&self) -> NarrowingInputs<'_> {
        NarrowingInputs::builder()
            .admitted(AdmittedNarrowings::ENTITIES)
            .entity_type(self.entity_type.as_ref())
            .entity_selectors(&self.entity_selectors)
            .attrs(self.attrs.as_deref())
            .q(self.q.as_ref())
            .geo(self.geo.0.as_ref())
            .local_scope(self.execution_scope())
            .build()
    }

    /// Whether the evolutions a validated request answers with are written
    /// with the `createdAt` and `modifiedAt` of their instances.
    #[must_use]
    pub fn written_system_times(&self) -> SysAttrsInclusion {
        self.sys_attrs().in_temporal_evolution(self.selected_format(), self.timeproperty_or_default())
    }

    /// The temporal representation a validated request selected.
    ///
    /// The infallible counterpart of [`Self::parse_format`], read once the
    /// request has been validated and there is no rejection left to make.
    #[must_use]
    pub fn selected_format(&self) -> TemporalFormat {
        selected_representation(self.format.as_ref(), self.options.as_ref())
    }

    /// Validate the parameters for `operation`, with temporal Linked Entity
    /// retrieval as `linked_retrieval` says, and admit the `q` under
    /// `admission`, the broker's complexity limits and `q_target_languages`
    /// level.
    ///
    /// The query and the Entity Map it creates require `timerel` and `timeAt`;
    /// the single-entity retrieval takes both or neither.
    ///
    /// # Errors
    ///
    /// Returns [`ParameterError::WildcardTypeWithLocalFalse`] when
    /// `type=*` meets `local=false`, [`ParameterError::Projection`] for the
    /// clause 4.21 selector conflicts, the Linked Entity admission errors when a nested
    /// projection term, a `q` hop or a retrieving `join` references a Linked
    /// Entity the operation does not reach (clauses 5.7.3.4, 5.7.4.4 and
    /// 5.14.5.4), [`ParameterError::InlineJoinWithoutInstances`] when
    /// `join=inline` meets a representation with no instance to nest under,
    /// [`ParameterError::Query`] carrying a temporal-ordering failure for an
    /// ordering clause 5.7.4.3 does not admit,
    /// [`ParameterError::TimerelTimeatRequired`] and
    /// [`ParameterError::SelectorRequired`] when a query endpoint omits the
    /// temporal window or every entity selector,
    /// [`ParameterError::Query`] when the `timerel`, `timeAt` and `endTimeAt`
    /// group names no interval or the `q` is too complex (clause 5.5.6) or
    /// names a target language `admission` does not admit,
    /// [`ParameterError::AggrMethodsRequired`] when
    /// `format=aggregatedValues` carries no aggregation methods,
    /// [`ParameterError::AggregationWithoutAggregatedValues`] when the
    /// aggregation parameters meet any other format, and
    /// [`ParameterError::EntityMapLifetimeWithoutEntityMap`] when a query or a
    /// retrieval names a map lifetime without asking for a map.
    pub fn admit(
        self,
        operation: TemporalQueryOperation,
        linked_retrieval: TemporalJoin,
        admission: FilterAdmission,
    ) -> Result<AdmittedTemporalRequest, ParameterError> {
        // Clause 6.3.20: a `format` or `options` value Table 6.3.12-1 does not
        // define is refused here rather than during deserialisation, where the
        // error type would have been lost.
        self.parse_format()?;
        // The link of a page writes the most instances any Attribute is owed as its
        // `lastN`, so a list beside another one is no such link's.
        if self.page_last_n.as_ref().is_some_and(|owed| self.last_n != Some(owed.most())) {
            return Err(ParameterError::PageLastNMisfit);
        }
        // Table 6.18.3.2-1: with `type=*`, "local is implicitly set to true and
        // shall not be explicitly set to false".
        require_wildcard_locality(self.local, self.entity_type.as_ref(), &self.entity_selectors)?;
        // Clause 4.21: the temporal API carries the same three selectors and
        // inherits the rule about combining them unchanged.
        check_projection_exclusivity(ProjectionSelectors {
            pick: Presence::of(self.pick.as_deref()),
            omit: Presence::of(self.omit.as_deref()),
            attrs: Presence::of(self.attrs.as_deref()),
        })?;
        let linked = LinkedRequest::builder()
            .pick(self.pick.as_deref())
            .omit(self.omit.as_deref())
            .join(self.join)
            .join_level(self.join_level)
            .contained_by(self.contained_by.as_deref())
            .build();
        admit_request(operation.linked(linked_retrieval), &linked)?;
        let hops = FilterHops::new(operation.linked(linked_retrieval), self.join, self.join_level);
        let filter = self.q.as_ref().map(|q| admit_q_filter::<ParameterError, _>(q, admission, &hops)).transpose()?;
        match operation {
            TemporalQueryOperation::Query | TemporalQueryOperation::Retrieve => {
                require_entity_map_for_lifetime(self.entity_map, self.entity_map_lifetime.as_ref())?;
            }
            TemporalQueryOperation::EntityMap => {}
        }
        // Clause 4.5.23 nests a linked entity under the attribute instance that
        // names it. The simplified representation of clause 4.5.5 and the
        // aggregated one of clause 4.5.19 both collapse instances into value
        // arrays, leaving nothing to nest under, so `join=inline` has no
        // meaning there and is refused rather than silently ignored. A flat
        // join stays available: it puts the linked entities beside the roots
        // and needs no nesting site.
        if self.join == Some(JoinMode::Inline) {
            let format = self.parse_format()?;
            match format {
                // The grouped extension format collapses instances the same way
                // the aggregated one does, so it has no nesting site either.
                TemporalFormat::TemporalValues | TemporalFormat::AggregatedValues | TemporalFormat::GroupedValues => {
                    return Err(ParameterError::InlineJoinWithoutInstances(format));
                }
                TemporalFormat::Normalized => {}
            }
        }
        // Which orderings clause 5.7.4.3 admits is a property of the ordering
        // itself; the request seam asks the compiled form rather than
        // restating the rule, and compilation later reads the same answer.
        TemporalEntityOrdering::of_parameters(&self.ordering)
            .map_err(QueryError::from)
            .map_err(ParameterError::Query)?;
        if matches!(operation, TemporalQueryOperation::Query | TemporalQueryOperation::EntityMap) {
            if self.timerel.is_none() || self.time_at.is_none() {
                return Err(ParameterError::TimerelTimeatRequired);
            }
            // Clause 5.7.4.4 states the clause 5.7.2.4 rule word for word,
            // local-scope exemption included.
            require_narrowing(&self.narrowing_inputs())?;
        }
        // The `timerel`/`timeAt`/`endTimeAt` combination rule is owned by the
        // interval, so the request seam builds it rather than re-deriving it.
        self.window().map_err(ParameterError::Query)?;
        self.validate_aggregation()?;
        self.validate_grouping(admission.language_targeting)?;
        Ok(AdmittedTemporalRequest::admitted(self, filter))
    }

    /// Whether the request holds a parameter of an aggregation: the `aggrMethods`
    /// and `aggrPeriodDuration` of clause 4.5.19, or the `aggrGroupBy` of the
    /// grouping extension.
    #[must_use]
    pub const fn holds_an_aggregation(&self) -> bool {
        self.aggr_methods.is_some() || self.aggr_period_duration.is_some() || self.aggr_group_by.is_some()
    }

    /// Whether `aggregatedValues` is named by the supported `format` or by the
    /// supported `options`, whichever of them wins the representation.
    ///
    /// Tables 6.18.3.2-1 and 6.19.3.1-1 apply `aggrPeriodDuration` "only if
    /// aggregatedValues is present in the format or options parameter", and
    /// clause 5.7.3 lets `format` take precedence over `options`. A request
    /// whose `format` wins with another representation therefore still names
    /// aggregated values, and its aggregation parameters are ignored rather
    /// than refused.
    fn names_aggregated_values(&self) -> bool {
        let in_format = self
            .format
            .as_ref()
            .and_then(WrittenValue::if_supported)
            .is_some_and(TemporalFormat::is_aggregated);
        let in_options = self
            .options
            .as_ref()
            .and_then(WrittenValue::if_supported)
            .and_then(SelectedRepresentation::representation)
            .is_some_and(|format| format.is_aggregated());
        in_format || in_options
    }

    /// Validate the clause 4.5.19 aggregation parameters against the format.
    ///
    /// Tables 6.18.3.2-1 and 6.19.3.1-1 make `aggrMethods` mandatory and
    /// `aggrPeriodDuration` applicable "only if aggregatedValues is present in
    /// the format or options parameter". Both the standard aggregated format
    /// and the grouped extension format apply the methods, so both require
    /// them when they win the representation. When another format wins but
    /// `options` still names aggregated values, the parameters are admitted
    /// and ignored. Without aggregated values named anywhere they have no use.
    ///
    /// # Errors
    ///
    /// Returns [`ParameterError::AggrMethodsRequired`] when a winning
    /// aggregated format carries no methods,
    /// [`ParameterError::AggregationWithoutAggregatedValues`] when
    /// `aggrMethods` or `aggrPeriodDuration` meets a request that names no
    /// aggregated values.
    fn validate_aggregation(&self) -> Result<(), ParameterError> {
        let effective_aggregated = self.parse_format()?.is_aggregated();
        match (
            effective_aggregated,
            self.names_aggregated_values(),
            self.aggr_methods.is_some(),
            self.aggr_period_duration.is_some(),
        ) {
            (true, _, false, _) => Err(ParameterError::AggrMethodsRequired),
            (false, false, true, _) | (false, false, _, true) => Err(ParameterError::AggregationWithoutAggregatedValues),
            (true, _, true, _) | (false, true, _, _) | (false, false, false, false) => Ok(()),
        }
    }

    /// Validate the `aggrGroupBy` grouping extension parameter, its target
    /// languages under `level`, as those of `q` are.
    ///
    /// The parameter is inert unless present, so a broker with the extension
    /// disabled (where the HTTP gate has already refused a non-empty value)
    /// reaches here only with `aggr_group_by` absent and passes unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`ParameterError::AggrGroupByWithoutGroupedValues`] when grouping
    /// is asked for outside the grouped format,
    /// [`ParameterError::AggrGroupByInvalid`] when the value is not a well-formed
    /// grouping or names a target language `level` does not admit,
    /// [`ParameterError::LastNWithGrouping`] when it is combined with
    /// `lastN`, and [`ParameterError::AggrGroupByOnAggregatedAttribute`] when a
    /// key names an attribute the request also aggregates.
    fn validate_grouping(&self, level: LanguageTargeting) -> Result<(), ParameterError> {
        let Some(raw) = self.aggr_group_by.as_deref() else {
            return Ok(());
        };
        if !self.parse_format()?.is_grouped() {
            return Err(ParameterError::AggrGroupByWithoutGroupedValues);
        }
        let grouping = raw.parse::<AggregationGrouping>().map_err(ParameterError::AggrGroupByInvalid)?;
        grouping.admit(level).map_err(ParameterError::AggrGroupByInvalid)?;
        if self.last_n.is_some() {
            return Err(ParameterError::LastNWithGrouping);
        }
        // Self-reference: grouping by an attribute the request also aggregates
        // is ambiguous, so it must be spelled out rather than guessed. Compared
        // on the compact names both parameters carry at this stage.
        if let Some(attrs) = self.attrs.as_deref() {
            for path in grouping.value_keys() {
                if attrs.iter().any(|attr| attr.as_str() == path.attribute.as_str()) {
                    // clone: the error owns the offending name past the borrow of the parsed grouping.
                    return Err(ParameterError::AggrGroupByOnAggregatedAttribute(path.attribute.clone()));
                }
            }
        }
        Ok(())
    }
}
