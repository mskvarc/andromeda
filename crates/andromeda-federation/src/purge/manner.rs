//! What the purges of one registration carry beside what they name (clauses 4.3.6.1,
//! 4.3.6.6 and 6.3.19).

use crate::{
    error::FederationError,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::dataset_ids::written_dataset_ids,
    registration_payload::context_source_info,
};
use andromeda_ngsi_ld_model::{
    http_header_field::HttpHeaderField,
    registration::{ContextSourceRegistration, dataset_overlap::DatasetOverlap},
    registration_management::LocalScope,
};
use andromeda_ngsi_ld_query::dataset_selector::DatasetSelector;
use andromeda_ngsi_ld_request::decoded_pairs::decoded_pairs;
use iri_rs::IriBuf;
use pct::form;

/// What every purge of one registration carries beside the entities and the attributes it
/// names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PurgeManner {
    /// The other parameters the client wrote, spelled in the forwarding context.
    rest: String,
    /// The context the registration has a request written in, `None` for the one the
    /// client's request leads to.
    context: Option<IriBuf>,
    /// The `datasetId`s whose instances go, none where attributes go whole.
    datasets: Vec<DatasetSelector>,
    /// The header fields the registration has the source sent, such as its credentials.
    headers: Vec<HttpHeaderField>,
    /// Whether the source may pass the purge on.
    scope: LocalScope,
}

impl PurgeManner {
    /// The manner of the purges sent under `registration`: `rest`, spelled in its forwarding
    /// context, and those of the client's `datasetId`s that `datasets` leaves.
    ///
    /// # Errors
    ///
    /// As [`context_source_info`].
    pub(crate) fn of(registration: &ContextSourceRegistration, rest: String, datasets: DatasetOverlap<'_>) -> Result<PurgeManner, FederationError> {
        let info = context_source_info(registration)?;
        let management = registration.access.management.as_ref();
        Ok(PurgeManner {
            rest,
            context: info.jsonld_context,
            datasets: match datasets {
                DatasetOverlap::Requested(_) | DatasetOverlap::Both { .. } => datasets.forwarded().cloned().collect(), // clone: the purge outlives the client's query
                // A purge that names no `datasetId` deletes whole attributes (clause 5.6.21).
                DatasetOverlap::Unnamed | DatasetOverlap::Listed(_) => Vec::new(),
            },
            headers: info.custom,
            scope: management.and_then(|management| management.local_only).unwrap_or(LocalScope::Cascading),
        })
    }

    /// Whether the names of both are spelled in one context.
    pub(crate) fn is_spelled_as(&self, other: &PurgeManner) -> bool {
        self.context == other.context
    }

    /// Whether both name the same `datasetId`s, or none.
    pub(crate) fn has_the_datasets_of(&self, other: &PurgeManner) -> bool {
        let are_in = |some: &[DatasetSelector], others: &[DatasetSelector]| some.iter().all(|dataset| others.contains(dataset));
        are_in(&self.datasets, &other.datasets) && are_in(&other.datasets, &self.datasets)
    }

    /// Whether the source is told the same beside a request of each, whatever the order of the
    /// header fields, and so treats both alike.
    pub(crate) fn travels_as(&self, other: &PurgeManner) -> bool {
        let are_in = |some: &[HttpHeaderField], others: &[HttpHeaderField]| some.iter().all(|field| others.contains(field));
        self.scope == other.scope && are_in(&self.headers, &other.headers) && are_in(&other.headers, &self.headers)
    }

    /// Name the `datasetId`s of `other` as well.
    pub(crate) fn add_datasets_of(&mut self, other: &PurgeManner) {
        for dataset in &other.datasets {
            if !self.datasets.contains(dataset) {
                self.datasets.push(dataset.clone()); // clone: both purges name it until the other is taken in
            }
        }
    }

    /// The parameters that narrow the entities a purge selects as they do those of a query.
    pub(crate) fn filters(&self) -> Vec<(ForwardedParameter, String)> {
        decoded_pairs(&self.rest)
            .filter_map(|(name, value)| Some((name.parse().ok()?, value.into_owned())))
            .filter(|(parameter, _)| is_filter(*parameter))
            .collect()
    }

    /// The parameters every purge carries, form-encoded.
    pub(crate) fn to_query_string(&self) -> String {
        let mut query = self.rest.clone(); // clone: each purge writes the parameters itself
        if let Some(datasets) = written_dataset_ids(&self.datasets) {
            form::Serializer::new(&mut query).append_pair(&ForwardedParameter::DatasetId.to_string(), &datasets);
        }
        query
    }
}

/// Whether `parameter` narrows the entities a purge selects as it does those of a query
/// (Table 6.4.3.3-1).
const fn is_filter(parameter: ForwardedParameter) -> bool {
    match parameter {
        ForwardedParameter::Attrs
        | ForwardedParameter::Q
        | ForwardedParameter::JsonKeys
        | ForwardedParameter::Georel
        | ForwardedParameter::Geometry
        | ForwardedParameter::Coordinates
        | ForwardedParameter::Geoproperty
        | ForwardedParameter::ScopeQ
        | ForwardedParameter::Csf => true,
        ForwardedParameter::Id
        | ForwardedParameter::Type
        | ForwardedParameter::IdPattern
        | ForwardedParameter::Limit
        | ForwardedParameter::Offset
        | ForwardedParameter::DatasetId
        | ForwardedParameter::Format
        | ForwardedParameter::Options
        | ForwardedParameter::Timerel
        | ForwardedParameter::TimeAt
        | ForwardedParameter::EndTimeAt
        | ForwardedParameter::Timeproperty
        | ForwardedParameter::LastN
        | ForwardedParameter::AggrMethods
        | ForwardedParameter::AggrPeriodDuration
        | ForwardedParameter::Join
        | ForwardedParameter::JoinLevel
        | ForwardedParameter::ContainedBy
        | ForwardedParameter::ExpandValues
        | ForwardedParameter::Pick
        | ForwardedParameter::Omit
        | ForwardedParameter::EntityMapLifetime
        | ForwardedParameter::Drop
        | ForwardedParameter::Keep => false,
    }
}
