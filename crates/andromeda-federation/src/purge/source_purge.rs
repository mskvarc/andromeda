//! One purge a source is to be sent, for one registration or for several of it (clauses
//! 4.3.6.1 and 5.6.21.4).

use crate::{
    error::FederationError,
    forwarded_query::{ForwardedQuery, id_chunks::FORWARDED_URL_BUDGET, purge_selection::PurgeSelection},
    forwarding_url::forwarding_url,
    purge::{manner::PurgeManner, turns::PurgeTurn},
};
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use url::Url;

/// One purge a source is to be sent.
#[derive(Debug, Clone)]
pub(crate) struct SourcePurge<'a> {
    /// The registration it is sent under.
    lead: &'a ContextSourceRegistration,
    /// The others whose part of the client's purge it carries out as well.
    others: Vec<&'a ContextSourceRegistration>,
    /// What it names.
    pub(crate) selection: PurgeSelection,
    /// What it carries beside that.
    manner: PurgeManner,
}

impl<'a> SourcePurge<'a> {
    /// The purge of `selection` under `registration` alone.
    pub(crate) const fn new(registration: &'a ContextSourceRegistration, selection: PurgeSelection, manner: PurgeManner) -> SourcePurge<'a> {
        SourcePurge {
            lead: registration,
            others: Vec::new(),
            selection,
            manner,
        }
    }

    /// The registration it is sent under.
    pub(crate) const fn lead(&self) -> &'a ContextSourceRegistration {
        self.lead
    }

    /// The registrations whose part of the client's purge it carries out, the one it is sent
    /// under first.
    pub(crate) fn registrations(&self) -> impl Iterator<Item = &'a ContextSourceRegistration> {
        [self.lead].into_iter().chain(self.others.iter().copied())
    }

    /// Whether it carries out a part of `registration`.
    pub(crate) fn is_under(&self, registration: &ContextSourceRegistration) -> bool {
        self.registrations().any(|own| own.id == registration.id)
    }

    /// When it is sent.
    pub(crate) const fn turn(&self) -> PurgeTurn {
        self.selection.turn()
    }

    /// Whether a query for the entities of each asks the source the same way, so that one
    /// finds what the other would.
    pub(crate) fn is_asked_as(&self, other: &SourcePurge<'_>) -> bool {
        self.manner.travels_as(&other.manner)
    }

    /// Whether the names of both are spelled in one context.
    pub(crate) fn is_spelled_as(&self, other: &SourcePurge<'_>) -> bool {
        self.manner.is_spelled_as(&other.manner)
    }

    /// Whether the entities each hides from the other are ones it has deleted the same of
    /// what the filters read.
    pub(crate) fn hides_the_same_as(&self, other: &SourcePurge<'_>) -> bool {
        self.manner.has_the_datasets_of(&other.manner) && self.selection.hides_the_same_as(&other.selection)
    }

    /// Whether one request can delete of an entity what this purge and `other` do, and nothing
    /// else. It has one list of `datasetId`s for all its attributes.
    pub(crate) fn can_absorb(&self, other: &SourcePurge<'_>) -> bool {
        self.manner.travels_as(&other.manner) && (self.manner.has_the_datasets_of(&other.manner) || self.selection.deletes_the_same_as(&other.selection))
    }

    /// Take in what goes of the same entities by `other`, one it [can](SourcePurge::can_absorb).
    pub(crate) fn absorb(&mut self, other: SourcePurge<'a>) {
        self.add_registrations_of(&other);
        self.manner.add_datasets_of(&other.manner);
        let is_spelled_alike = self.manner.is_spelled_as(&other.manner);
        self.selection.join(if is_spelled_alike { other.selection } else { other.selection.in_full() });
    }

    /// Stand for the registrations of `other` as well.
    pub(crate) fn add_registrations_of(&mut self, other: &SourcePurge<'a>) {
        for registration in other.registrations() {
            if !self.is_under(registration) {
                self.others.push(registration);
            }
        }
    }

    /// Whether nothing but the identifiers tells this purge from `other`.
    pub(crate) fn differs_by_identifiers_from(&self, other: &SourcePurge<'_>) -> bool {
        self.manner == other.manner
            && self.registrations().map(|own| &own.id).eq(other.registrations().map(|other| &other.id))
            && self.selection.differs_by_identifiers_from(&other.selection)
    }

    /// The same purge of `selection`.
    pub(crate) fn of(&self, selection: PurgeSelection) -> SourcePurge<'a> {
        SourcePurge {
            lead: self.lead,
            others: self.others.clone(), // clone: each part of a purge is sent and reported as the purge is
            selection,
            manner: self.manner.clone(),
        }
    }

    /// The purge of what the filters read alone, after one of whatever else goes.
    pub(crate) fn apart(self) -> Vec<SourcePurge<'a>> {
        let parts = self.selection.clone().apart().into_iter(); // clone: each part keeps what the purge carries beside it
        parts.map(|selection| self.of(selection)).collect()
    }

    /// The query for the entities it names, under the filters it carries.
    pub(crate) fn query(&self) -> ForwardedQuery {
        self.selection.query(&self.manner.filters())
    }

    /// The purge with its URL. Entities whose names fit no URL together are spread over
    /// several.
    ///
    /// # Errors
    ///
    /// Returns [`FederationError::Internal`] when the endpoint is no base of a URL.
    pub(crate) fn addressed(&self) -> Result<Vec<(Url, SourcePurge<'a>)>, FederationError> {
        let rest = self.manner.to_query_string();
        let entities = |query: &str| forwarding_url(self.lead.access.endpoint.url(), &["entities"], Some(query));
        let beside = entities(&rest)?;
        let fits = |selection: &PurgeSelection| beside.as_str().len() + 1 + selection.to_query_string().len() <= FORWARDED_URL_BUDGET;
        let parts = self.selection.clone().spread(&fits).into_iter(); // clone: a purge that can't be addressed is reported by what it names
        parts
            .map(|selection| {
                let selected = selection.to_query_string();
                let written = [selected.as_str(), rest.as_str()];
                let query = written.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("&");
                Ok((entities(&query)?, self.of(selection)))
            })
            .collect()
    }
}
