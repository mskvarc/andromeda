//! The purges one registration is sent for a client's purge (clauses 4.3.6.1 and
//! 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_query::{id_chunks::FORWARDED_URL_BUDGET, purge_selection::PurgeSelection},
    forwarding_url::forwarding_url,
    purge_turns::PurgeTurn,
};
use url::Url;

/// What the source of one registration is sent, spelled in its forwarding context.
#[derive(Default)]
pub(crate) struct RegistrationPurges {
    /// What each purge names.
    selections: Vec<PurgeSelection>,
    /// The other parameters the client wrote, which every purge carries.
    rest: String,
}

impl RegistrationPurges {
    /// One purge for each of `selections`, beside `rest`.
    pub(crate) const fn new(selections: Vec<PurgeSelection>, rest: String) -> RegistrationPurges {
        RegistrationPurges { selections, rest }
    }

    /// Whether the client's purge deletes nothing the registration covers.
    pub(crate) const fn is_empty(&self) -> bool {
        self.selections.is_empty()
    }

    /// How many of them delete an attribute the client's filters read.
    pub(crate) fn last_count(&self) -> usize {
        self.selections.iter().filter(|selection| selection.turn() == PurgeTurn::Last).count()
    }

    /// The same purges, with what the filters read deleted by purges of their own.
    ///
    /// Of several purges a source gets last, the first hides the entities from the
    /// others. Those then have nothing left to delete but the attribute that is gone.
    pub(crate) fn apart(self) -> RegistrationPurges {
        RegistrationPurges {
            selections: self.selections.into_iter().flat_map(PurgeSelection::apart).collect(),
            rest: self.rest,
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
