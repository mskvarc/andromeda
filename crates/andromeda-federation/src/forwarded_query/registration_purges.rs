//! The purges one registration is sent for a client's purge (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_parameter::ForwardedParameter,
    forwarded_query::{ForwardedQuery, id_chunks::FORWARDED_URL_BUDGET, purge_selection::PurgeSelection},
    forwarding_url::forwarding_url,
    purge_turns::PurgeTurn,
};
use andromeda_entity_map::contribution::AnswerExtent;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use std::mem;
use url::{Url, form_urlencoded};

/// What the source of one registration is sent, spelled in its forwarding context.
#[derive(Default)]
pub(crate) struct RegistrationPurges {
    /// What each purge names.
    selections: Vec<PurgeSelection>,
    /// The other parameters the client wrote, which every purge carries.
    rest: String,
    /// What the source may hold beside the entities it named, as it warned.
    left_out: Vec<PurgeSelection>,
}

impl RegistrationPurges {
    /// One purge for each of `selections`, beside `rest`.
    pub(crate) const fn new(selections: Vec<PurgeSelection>, rest: String) -> RegistrationPurges {
        RegistrationPurges {
            selections,
            rest,
            left_out: Vec::new(),
        }
    }

    /// What each purge names.
    pub(crate) fn into_selections(self) -> Vec<PurgeSelection> {
        self.selections
    }

    /// Take out what the source may hold beside the entities it named, as it warned.
    pub(crate) fn take_left_out(&mut self) -> Vec<PurgeSelection> {
        mem::take(&mut self.left_out)
    }

    /// Whether the client's purge deletes nothing the registration covers.
    pub(crate) const fn is_empty(&self) -> bool {
        self.selections.is_empty()
    }

    /// The queries for the entities of those purges that a registered pattern narrows
    /// beside the client's: the entities each names, under the filters every purge carries.
    pub(crate) fn queries(&self) -> Vec<ForwardedQuery> {
        let filters: Vec<(ForwardedParameter, String)> = form_urlencoded::parse(self.rest.as_bytes())
            .filter_map(|(name, value)| Some((name.parse().ok()?, value.into_owned())))
            .filter(|(parameter, _)| is_filter(*parameter))
            .collect();
        self.selections.iter().filter_map(|selection| selection.query(&filters)).collect()
    }

    /// The same purges, with those [`queries`](RegistrationPurges::queries) asks about
    /// naming the entities of `answered`, the identifiers its answers hold in the same
    /// order and whether each answer is whole. One whose entities the source holds none of
    /// is dropped, and those that name the same ones become one.
    pub(crate) fn naming(self, answered: Vec<(Vec<Identifier>, AnswerExtent)>) -> RegistrationPurges {
        let mut answered = answered.into_iter();
        let mut selections = Vec::with_capacity(self.selections.len());
        let mut left_out = self.left_out;
        for selection in self.selections {
            if selection.is_settled() {
                selection.join_into(&mut selections);
            } else if let Some((ids, extent)) = answered.next() {
                if extent == AnswerExtent::InPart {
                    left_out.push(selection.but(&ids));
                }
                if let Some(named) = selection.naming(ids) {
                    named.join_into(&mut selections);
                }
            }
        }
        RegistrationPurges {
            selections,
            rest: self.rest,
            left_out,
        }
    }

    /// How many of them delete an attribute the client's filters read.
    pub(crate) fn last_count(&self) -> usize {
        self.selections.iter().filter(|selection| selection.turn() == PurgeTurn::Last).count()
    }

    /// The same purges, with what the filters read deleted by purges of their own.
    ///
    /// Of several purges a source gets last, the first hides the entities from the
    /// others. What no filter reads has gone before that then.
    pub(crate) fn apart(self) -> RegistrationPurges {
        RegistrationPurges {
            selections: self.selections.into_iter().flat_map(PurgeSelection::apart).collect(),
            ..self
        }
    }

    /// Each purge with its URL at `endpoint`. Entities whose names fit no URL together
    /// are spread over several.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when the endpoint is no base of a URL.
    pub(crate) fn addressed(self, endpoint: &Url) -> Result<Vec<(Url, PurgeSelection)>, FederationError> {
        let entities = |query: &str| forwarding_url(endpoint, &["entities"], Some(query));
        let beside = entities(&self.rest)?;
        let fits = |selection: &PurgeSelection| beside.as_str().len() + 1 + selection.to_query_string().len() <= FORWARDED_URL_BUDGET;
        let purges = self.selections.into_iter().flat_map(|selection| selection.spread(&fits));
        purges
            .map(|purge| {
                let selected = purge.to_query_string();
                let written = [selected.as_str(), self.rest.as_str()];
                let query = written.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("&");
                Ok((entities(&query)?, purge))
            })
            .collect()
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
