//! The parameters of Retrieve Temporal Evolution of an Entity (clause 5.7.3,
//! bound to `GET /temporal/entities/{entityId}` by clause 6.19.3.1).
//!
//! Table 6.19.3.1-1 lists the window (`timerel`, `timeAt`, `endTimeAt`,
//! `timeproperty`), `lastN`, the projection (`attrs`, `pick`, `omit`),
//! `datasetId`, `lang` and the aggregation (`aggrMethods`,
//! `aggrPeriodDuration`). Clauses 6.3.11 and 6.3.12 add `format` and
//! `options`, clause 6.3.18 adds `local`, and clause 5.7.3.3 adds the
//! `entityMap` flag and its suggested lifetime, which the table leaves out.
//! The `temporal_linked_retrieval` and `temporal_aggregation_grouping` extensions
//! add `join`, `joinLevel`, `containedBy` and `aggrGroupBy`, which the
//! binding's extension gate refuses while they are off. `pageLastN` is no
//! parameter a client writes: the `next` link of a page under `lastN` carries it.
//! One entity's history
//! is no collection clause 4.12 pages, and the operation selects no entity, so
//! every other parameter of Query Temporal Evolution of Entities is one it does
//! not define (clause 6.3.20).

use crate::{
    options::TemporalRepresentationOptions,
    query::{
        deserialization::{
            deserialize_optional_attribute_names,
            deserialize_optional_dataset_selectors,
            deserialize_optional_iso8601_duration,
            deserialize_optional_join_level,
            deserialize_optional_positive_integer,
            deserialize_optional_projection_terms,
            deserialize_optional_uri_csv,
        },
        temporal::{
            TemporalQueryParameters,
            deserialization::{deserialize_optional_aggr_methods, deserialize_optional_owed_instances},
        },
    },
    query_parameter::{QueryParameter, QueryParameterSet},
    query_parameter_set,
    representation_parameter::WrittenValue,
};
use andromeda_http_headers::language::LanguageFilter;
use andromeda_ngsi_ld_lexicon::{
    aggr_method::AggrMethod,
    attribute_name::AttributeName,
    duration::Iso8601Duration,
    identifier::Identifier,
    temporal_format::TemporalFormat,
    time::instant_serde,
    time_prop::TimeProp,
    time_rel::TimeRel,
};
use andromeda_ngsi_ld_query::{
    dataset_selector::DatasetSelector,
    defined_token::deserialize_optional_token,
    projection::written_projection_term::WrittenProjectionTerm,
    query_flag::deserialize_optional_flag,
    temporal::{
        aggregation_period::{AggregationPeriod, optional},
        owed_instances::OwedInstances,
    },
};
use andromeda_ngsi_ld_representation::join_mode::JoinMode;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::num::NonZeroU32;

/// Raw parameters of one Retrieve Temporal Evolution of an Entity request, in
/// their compact form before context expansion.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalRetrieveParameters {
    /// How the window relates to the given instants (clause 4.11 `timerel`).
    #[serde(default, deserialize_with = "deserialize_optional_token")]
    pub timerel: Option<TimeRel>,
    /// The instant the window is anchored at (`timeAt`).
    #[serde(rename = "timeAt", default, deserialize_with = "instant_serde::optional::deserialize")]
    pub time_at: Option<DateTime<Utc>>,
    /// The closing instant, required by `timerel=between` (`endTimeAt`).
    #[serde(rename = "endTimeAt", default, deserialize_with = "instant_serde::optional::deserialize")]
    pub end_time_at: Option<DateTime<Utc>>,
    /// The temporal property the window applies to (clause 4.8 `timeproperty`).
    #[serde(default, deserialize_with = "deserialize_optional_token")]
    pub timeproperty: Option<TimeProp>,
    /// How many instances per attribute the response carries (`lastN`).
    #[serde(rename = "lastN", default, deserialize_with = "deserialize_optional_positive_integer")]
    pub last_n: Option<NonZeroU32>,
    /// The Attributes the earlier pages of a `lastN` still owe instances, each with
    /// how many, as the `next` link of the page before spells them (`pageLastN`).
    #[serde(rename = "pageLastN", default, deserialize_with = "deserialize_optional_owed_instances")]
    pub page_last_n: Option<OwedInstances>,
    /// Attributes the response is narrowed to, comma-separated (`attrs`).
    #[serde(default, deserialize_with = "deserialize_optional_attribute_names")]
    pub attrs: Option<Vec<AttributeName>>,
    /// Members the response is narrowed to (clause 4.21 `pick`).
    #[serde(default, deserialize_with = "deserialize_optional_projection_terms")]
    pub pick: Option<Vec<WrittenProjectionTerm>>,
    /// Members the response drops (clause 4.21 `omit`).
    #[serde(default, deserialize_with = "deserialize_optional_projection_terms")]
    pub omit: Option<Vec<WrittenProjectionTerm>>,
    /// Dataset instances to select, comma-separated (`datasetId`).
    #[serde(rename = "datasetId")]
    #[serde(default, deserialize_with = "deserialize_optional_dataset_selectors")]
    pub dataset_id: Option<Vec<DatasetSelector>>,
    /// Clause-4.15 natural-language selection preferences.
    #[serde(default)]
    pub lang: Option<LanguageFilter>,
    /// The aggregation methods, comma-separated (clause 4.5.19 `aggrMethods`).
    #[serde(rename = "aggrMethods")]
    #[serde(default, deserialize_with = "deserialize_optional_aggr_methods")]
    pub aggr_methods: Option<Vec<AggrMethod>>,
    /// The aggregation bucket width, as an ISO 8601 duration (`aggrPeriodDuration`).
    #[serde(rename = "aggrPeriodDuration")]
    #[serde(default, with = "optional")]
    pub aggr_period_duration: Option<AggregationPeriod>,
    /// The grouping within each aggregation period (`aggrGroupBy`, the
    /// `temporal_aggregation_grouping` extension).
    #[serde(rename = "aggrGroupBy")]
    pub aggr_group_by: Option<String>,
    /// The representation the response uses (clause 4.5.1 `format`).
    pub format: Option<WrittenValue<TemporalFormat>>,
    /// Typed temporal representation and system-attribute options (`options`).
    pub options: Option<WrittenValue<TemporalRepresentationOptions>>,
    /// Whether the operation is confined to this broker (clause 6.3.18 `local`).
    #[serde(default, deserialize_with = "deserialize_optional_flag")]
    pub local: Option<bool>,
    /// Whether the location of the `EntityMap` used is returned, one being
    /// created when none is in use (clause 5.7.3.3 `entityMap`).
    #[serde(rename = "entityMap")]
    #[serde(default, deserialize_with = "deserialize_optional_flag")]
    pub entity_map: Option<bool>,
    /// The suggested lifetime of a created `EntityMap` (clause 5.7.3.3
    /// `entityMapLifetime`).
    #[serde(rename = "entityMapLifetime")]
    #[serde(default, deserialize_with = "deserialize_optional_iso8601_duration")]
    pub entity_map_lifetime: Option<Iso8601Duration>,
    /// How linked entities reach the response (clause 4.5.23 `join`, the
    /// `temporal_linked_retrieval` extension).
    #[serde(default, deserialize_with = "deserialize_optional_token")]
    pub join: Option<JoinMode>,
    /// How many links deep the traversal goes (`joinLevel`).
    #[serde(rename = "joinLevel")]
    #[serde(default, deserialize_with = "deserialize_optional_join_level")]
    pub join_level: Option<NonZeroU32>,
    /// Entity identifiers the client already holds (`containedBy`).
    #[serde(rename = "containedBy")]
    #[serde(default, deserialize_with = "deserialize_optional_uri_csv")]
    pub contained_by: Option<Vec<Identifier>>,
}

query_parameter_set!(TemporalRetrieveParameters {
    Timerel,
    TimeAt,
    EndTimeAt,
    Timeproperty,
    LastN,
    PageLastN,
    Attrs,
    Pick,
    Omit,
    DatasetId,
    Lang,
    AggrMethods,
    AggrPeriodDuration,
    AggrGroupBy,
    Format,
    Options,
    Local,
    EntityMap,
    EntityMapLifetime,
    Join,
    JoinLevel,
    ContainedBy
});

impl From<TemporalRetrieveParameters> for TemporalQueryParameters {
    /// The retrieval as the temporal query model reads it: the members the
    /// retrieval does not define stay absent.
    fn from(retrieve: TemporalRetrieveParameters) -> TemporalQueryParameters {
        TemporalQueryParameters::builder()
            .timerel(retrieve.timerel)
            .time_at(retrieve.time_at)
            .end_time_at(retrieve.end_time_at)
            .timeproperty(retrieve.timeproperty)
            .last_n(retrieve.last_n)
            .page_last_n(retrieve.page_last_n)
            .attrs(retrieve.attrs)
            .pick(retrieve.pick)
            .omit(retrieve.omit)
            .dataset_id(retrieve.dataset_id)
            .lang(retrieve.lang)
            .aggr_methods(retrieve.aggr_methods)
            .aggr_period_duration(retrieve.aggr_period_duration)
            .aggr_group_by(retrieve.aggr_group_by)
            .format(retrieve.format)
            .options(retrieve.options)
            .local(retrieve.local)
            .entity_map(retrieve.entity_map)
            .entity_map_lifetime(retrieve.entity_map_lifetime)
            .join(retrieve.join)
            .join_level(retrieve.join_level)
            .contained_by(retrieve.contained_by)
            .build()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::ParameterError,
        query::{
            permissive_admission::PERMISSIVE,
            temporal::{TemporalQueryParameters, operation::TemporalQueryOperation, retrieve_parameters::TemporalRetrieveParameters},
        },
    };
    use andromeda_linked_retrieval::admission::TemporalJoin;
    use pretty_assertions::assert_eq;
    use std::num::NonZeroU32;

    fn params(query: &str) -> TemporalRetrieveParameters {
        serde_urlencoded::from_str(query).expect("a decodable retrieval")
    }

    /// Table 6.19.3.1-1, with `format`, `options`, `local` and the clause
    /// 5.7.3.3 Entity Map members, reaches the temporal query model.
    #[test]
    fn the_retrieval_parameters_reach_the_query_model() {
        let query = TemporalQueryParameters::from(params(
            "timerel=between&timeAt=2024-01-01T00:00:00Z&endTimeAt=2024-02-01T00:00:00Z&timeproperty=modifiedAt&lastN=3&attrs=speed&datasetId=@none&lang=en&format=aggregatedValues&aggrMethods=sum&aggrPeriodDuration=PT1H&local=true&entityMap=true&entityMapLifetime=PT1H",
        ));
        assert!(query.timerel.is_some() && query.time_at.is_some() && query.end_time_at.is_some() && query.timeproperty.is_some());
        assert_eq!(query.last_n.map(NonZeroU32::get), Some(3));
        assert!(query.attrs.is_some() && query.dataset_id.is_some() && query.lang.is_some() && query.format.is_some());
        assert!(query.aggr_methods.is_some() && query.aggr_period_duration.is_some());
        assert_eq!((query.local, query.entity_map), (Some(true), Some(true)));
        assert!(query.entity_map_lifetime.is_some());
        assert!(query.entity_type.is_none() && query.q.is_none() && query.page.is_absent());
    }

    /// Clause 5.7.3 and Tables 6.19.3.1-1: a winning `temporalValues` format
    /// ignores the aggregation parameters `options=aggregatedValues` admits,
    /// and without `aggregatedValues` anywhere they are refused.
    #[test]
    fn a_retrieval_applies_aggregation_when_format_or_options_names_aggregated_values() {
        let admitted = TemporalQueryParameters::from(params(
            "timerel=after&timeAt=2024-01-01T00:00:00Z&format=temporalValues&options=aggregatedValues&aggrMethods=sum",
        ));
        assert!(admitted.admit(TemporalQueryOperation::Retrieve, TemporalJoin::Spec, PERMISSIVE).is_ok());
        let refused = TemporalQueryParameters::from(params(
            "timerel=after&timeAt=2024-01-01T00:00:00Z&format=temporalValues&aggrMethods=sum&aggrPeriodDuration=PT1H",
        ));
        let error = refused
            .admit(TemporalQueryOperation::Retrieve, TemporalJoin::Spec, PERMISSIVE)
            .expect_err("no aggregated values named");
        assert!(matches!(error, ParameterError::AggregationWithoutAggregatedValues), "{error:?}");
    }

    /// The list the `next` link of a page carries reaches the query model, and a
    /// value that is no such list is refused.
    #[test]
    fn what_the_pages_before_left_owed_is_read() {
        let query = TemporalQueryParameters::from(params("lastN=15&pageLastN=5+speed%7C15+fuel+@none"));
        assert_eq!(query.page_last_n.map(|owed| owed.to_string()).as_deref(), Some("5 speed|15 fuel @none"));
        let refused = serde_urlencoded::from_str::<TemporalRetrieveParameters>("lastN=15&pageLastN=speed").expect_err("no list of counts");
        assert!(refused.to_string().contains("pageLastN"), "{refused}");
    }

    /// Only the link of a page writes the list, with the most any Attribute is owed as
    /// its `lastN`. One a client adds to another request is refused and never passed
    /// over.
    #[test]
    fn a_list_beside_another_last_n_is_refused() {
        for (query, admitted) in [
            ("lastN=15&pageLastN=5+speed%7C15+fuel", true),
            ("lastN=20&pageLastN=5+speed%7C15+fuel", false),
            ("pageLastN=15+fuel", false),
        ] {
            let query = format!("timerel=before&timeAt=2024-01-01T00:00:00Z&{query}");
            let read = TemporalQueryParameters::from(params(&query)).admit(TemporalQueryOperation::Retrieve, TemporalJoin::Spec, PERMISSIVE);
            assert_eq!(read.is_ok(), admitted, "{query}");
            assert!(read.is_ok() || matches!(read, Err(ParameterError::PageLastNMisfit)), "{query}");
        }
    }

    /// The extension members are read here and refused by the binding's gate
    /// while their extension is off.
    #[test]
    fn the_extension_members_are_read() {
        let query = TemporalQueryParameters::from(params(
            "join=flat&joinLevel=2&containedBy=urn:ngsi-ld:T:1&pick=speed&omit=type&aggrGroupBy=unitCode",
        ));
        assert!(query.join.is_some() && query.join_level.is_some() && query.contained_by.is_some());
        assert!(query.pick.is_some() && query.omit.is_some() && query.aggr_group_by.is_some());
    }

    /// Table 6.19.3.1-1 selects no entity and clause 4.12 pages no single
    /// history, so each of these is a parameter the operation does not define
    /// (clause 6.3.20).
    #[test]
    fn every_query_only_parameter_is_unknown() {
        for parameter in [
            "type=Vehicle",
            "id=urn:ngsi-ld:Vehicle:1",
            "idPattern=urn:.*",
            "q=speed>1",
            "georel=near%3BmaxDistance==1&geometry=Point&coordinates=[1,2]",
            "geoproperty=location",
            "scopeQ=/Madrid",
            "csf=tier==1",
            "orderBy=id",
            "collation=en",
            "expandValues=speed",
            "jsonKeys=speed",
            "splitEntities=true",
            "count=true",
            "limit=3",
            "offset=1",
            "cursor=abc",
        ] {
            let message = serde_urlencoded::from_str::<TemporalRetrieveParameters>(parameter)
                .expect_err(parameter)
                .to_string();
            assert!(message.contains("unknown field"), "{parameter}: {message}");
        }
    }
}
