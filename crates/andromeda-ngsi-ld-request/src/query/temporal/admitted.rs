//! A temporal query whose `q` filter request validation admitted.

use crate::query::{filter_not_admitted::FilterNotAdmitted, selection_mut::SelectionMut, temporal::TemporalQueryParameters};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, identifier::Identifier};
use andromeda_ngsi_ld_query::{
    filter::compilation::AdmittedFilter,
    temporal::{owed_instances::OwedInstances, window::TimeInterval},
};
use derive_more::Deref;
use std::num::NonZeroU32;

/// The parameters of a temporal query together with the admission of their `q`
/// (clauses 5.5.6, 5.7.3.4, 5.7.4.4 and 5.14.5.4).
///
/// Validation makes one for Retrieve Temporal Evolution, Query Temporal
/// Evolution, the Entity Map it creates and the temporal delete-by-query, and
/// every compilation reads the filter from it, so a filter is admitted once,
/// by the request that wrote it. The admitted filter is always the admission of
/// the parameters' `q`: the parameters are read through
/// [`Deref`](std::ops::Deref) and changed only through operations that leave
/// the `q` and its admission together.
#[derive(Debug, Clone, Deref)]
pub struct AdmittedTemporalRequest {
    /// The parameters validation read.
    #[deref]
    params: TemporalQueryParameters,
    /// The admission of `params.q`, `None` exactly when `params.q` is.
    filter: Option<AdmittedFilter>,
    /// The interval the query was asked with, where `params` read the rest of it.
    continued: Option<TimeInterval>,
}

impl AdmittedTemporalRequest {
    /// The parameters `filter` admitted the `q` of.
    pub(crate) const fn admitted(params: TemporalQueryParameters, filter: Option<AdmittedFilter>) -> AdmittedTemporalRequest {
        AdmittedTemporalRequest {
            params,
            filter,
            continued: None,
        }
    }

    /// The query of `params`, which name no `q` for an admission to cover.
    ///
    /// # Errors
    ///
    /// Returns [`FilterNotAdmitted`] when `params` carries a `q`.
    pub fn unfiltered(params: TemporalQueryParameters) -> Result<AdmittedTemporalRequest, FilterNotAdmitted> {
        match params.q {
            Some(_) => Err(FilterNotAdmitted),
            None => Ok(AdmittedTemporalRequest::admitted(params, None)),
        }
    }

    /// The request `asked`, which was made of this one, under the admission of its
    /// `q`.
    ///
    /// # Errors
    ///
    /// Returns [`FilterNotAdmitted`] when `asked` carries another `q` than this
    /// query.
    pub fn followed_by(&self, asked: &TemporalQueryParameters) -> Result<AdmittedTemporalRequest, FilterNotAdmitted> {
        if asked.q.is_some() && asked.q != self.params.q {
            return Err(FilterNotAdmitted);
        }
        Ok(AdmittedTemporalRequest {
            // clone: the request is judged under the admission of the query it follows
            params: asked.clone(),
            filter: self.filter.clone().filter(|_| asked.q.is_some()),
            continued: self.continued,
        })
    }

    /// The admission of the query's `q`, `None` when it carries none.
    #[must_use]
    pub const fn filter(&self) -> Option<&AdmittedFilter> {
        self.filter.as_ref()
    }

    /// The members an Entity Map holds the query to (clause 5.5.14).
    pub const fn selection_mut(&mut self) -> SelectionMut<'_> {
        SelectionMut {
            id: &mut self.params.id,
            id_pattern: self.params.id_pattern.as_ref(),
            entity_selectors: &mut self.params.entity_selectors,
        }
    }

    /// Ask the query of `entities` alone, entities its selection has already
    /// matched, keeping the filters and their admission.
    pub fn select_only(&mut self, entities: Vec<Identifier>) {
        self.params.select_only(entities);
    }

    /// This query counting every instance there is of the entities it selects.
    #[must_use]
    pub fn counting_every_instance(&self) -> AdmittedTemporalRequest {
        AdmittedTemporalRequest {
            params: self.params.counting_every_instance(),
            filter: self.filter.clone(), // clone: the client's query is still answered under its filter
            continued: self.continued,
        }
    }

    /// Read the page of a `lastN` the pages before left `owed`.
    pub fn set_owed(&mut self, owed: OwedInstances) {
        self.params.page_last_n = Some(owed);
    }

    /// This retrieval with the count its next page is asked for by.
    #[must_use]
    pub fn counted_for_pages(&self) -> AdmittedTemporalRequest {
        let mut counted = self.clone(); // clone: the client's query is still answered with the methods it asks for
        counted.params.count_for_pages();
        counted
    }

    /// This retrieval asking for the Attributes the pages before left `owed` alone,
    /// named as the client names them.
    #[must_use]
    pub fn narrowed_to_owed(&self, owed: &OwedInstances) -> AdmittedTemporalRequest {
        let mut narrowed = self.clone(); // clone: the part held here is read with the lists of the client
        narrowed.params.narrow_to_owed(owed);
        narrowed
    }

    /// This retrieval over the last `last_n` instances of each of `attributes` alone.
    #[must_use]
    pub fn over_the_last(&self, last_n: NonZeroU32, attributes: Vec<AttributeName>) -> AdmittedTemporalRequest {
        let mut narrowed = self.clone(); // clone: the retrieval is of its other Attributes too
        narrowed.params.last_n = Some(last_n);
        narrowed.params.attrs = Some(attributes);
        narrowed.params.page_last_n = None;
        narrowed
    }

    /// Read the instances of the rest `interval` of the window alone, of the entities
    /// the query selects over the window it was asked with (clause 5.7.4.4).
    pub fn read_on_over(&mut self, interval: TimeInterval) {
        if self.continued.is_none() {
            self.continued = self.params.window().ok().map(|window| window.interval);
        }
        self.params.set_interval(interval);
    }

    /// The interval the query was asked with, where it reads the rest of it alone.
    #[must_use]
    pub const fn continued(&self) -> Option<TimeInterval> {
        self.continued
    }

    /// Read the query over `interval` instead of the window it was asked with.
    pub const fn set_interval(&mut self, interval: TimeInterval) {
        self.params.set_interval(interval);
    }
}
