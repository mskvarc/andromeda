//! A page of Query Temporal Evolution of Entities (clause 5.7.4) answered one
//! Entity at a time.
//!
//! Clause 6.3.10 cuts every Entity of a response at one common instant, which
//! depends on the instances of every Entity of the page. A page none of whose
//! attribute streams can be cut (a `lastN` the page answers whole, or a page
//! of every instance) has no such cut to wait for. A page whose streams can
//! be cut settles its cut from the edge of every stream before any value is
//! read, and reads its history bounded by it. Either way each Entity is
//! rendered as soon as its history has arrived and is handed over before the
//! next one is read: the read holds one Entity's history at a time. An
//! aggregated page and a page holding the local part of a contributed Entity
//! read whole are answered assembled.

use crate::{
    error::TemporalError,
    port::history_reader::{HistoryStream, TemporalHistoryOutcome},
    read::{
        compacted_history::compact_history,
        query::{answers, settle_entity},
        rendered_entity::{history_page, render_history_page},
        response_cut::ResponseCut,
        unread_entity::UnreadEntity,
    },
    service::{TemporalQueryResult, TemporalQueryWarning, TemporalRange, TemporalService},
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::entity_compactor::EntityCompactor;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, attribute_type::AttributeType, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::temporal::{temporal_body::TemporalBody, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::{
    page_reach::PageReach,
    projection::expanded_projection::ExpandedProjection,
    temporal::{compiled::CompiledTemporalQuery, emptied_entity::EmptiedEntity},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_telemetry::operation::{OpenOperation, Outcome};
use futures::{StreamExt, TryStreamExt, stream::Fuse};
use std::collections::{HashMap, VecDeque};
use thiserror::Error;

/// The page a temporal query answers with.
pub enum TemporalQueryPage {
    /// A page read and rendered whole: its streams can be cut at a common
    /// instant, it is aggregated, or it holds a contributed Entity's local
    /// part read over its whole window.
    Assembled(Box<TemporalQueryResult>),
    /// A page whose Entities are read and rendered one at a time.
    Streamed(Box<StreamedTemporalPage>),
}

impl TemporalQueryPage {
    /// The page with every Entity it answers with read and rendered.
    ///
    /// # Errors
    ///
    /// As for [`StreamedTemporalPage::next_entity`].
    pub async fn collected(self) -> Result<TemporalQueryResult, TemporalError> {
        match self {
            TemporalQueryPage::Assembled(result) => Ok(*result),
            TemporalQueryPage::Streamed(page) => page.collected().await,
        }
    }
}

/// The Entities a temporal query's page selected, before any history of
/// theirs is read.
#[derive(Debug)]
pub(crate) struct SelectedPage {
    /// The Entities of the page this broker renders, in the page's order.
    pub(crate) entity_ids: Vec<Identifier>,
    /// The Entities of the page rendered from their merged instances instead.
    pub(crate) rendered_merged: Vec<Identifier>,
    /// The types of each Entity of the page, read from the temporal catalogue.
    pub(crate) entity_types: HashMap<Identifier, Vec<EntityTypeName>>,
    /// The number of matches, when the request asked for it (clause 6.3.13).
    pub(crate) total_count: Option<i64>,
    /// Whether the matches continue past the page (clause 5.5.9.1).
    pub(crate) reach: PageReach,
}

/// The attributes of each Entity a page's common cut leaves without an
/// instance and whose instances were not read, each with the family of the
/// first instance its page holds, or the failure that keeps the Entity from
/// rendering: that of the read of those families, or of the Entity's edges.
pub(crate) type UnreadAttributes = HashMap<Identifier, Result<Vec<(AttributeName, AttributeType)>, TemporalError>>;

/// The common cut a page is answered at, settled before its first Entity is
/// read (clause 6.3.10).
#[derive(Debug)]
pub(crate) struct PageCutting {
    /// The cut every Entity of the page is rendered at.
    pub(crate) cut: ResponseCut,
    /// The range the response reports, with the request that continues it.
    pub(crate) range: TemporalRange,
}

/// A temporal query's page whose Entities arrive one at a time, in the
/// page's order.
///
/// A page cut at a common instant carries its `Content-Range` before its
/// first Entity (clause 6.3.10); one no stream of which is cut is complete.
pub struct StreamedTemporalPage {
    /// The history of the page's Entities, in the page's order.
    history: Fuse<HistoryStream>,
    /// The Entities of the page not yet handed over, in the page's order.
    pending: VecDeque<Identifier>,
    /// The Entity the history handed over before the Entities ahead of it in
    /// the page, which have no history in the window, were settled.
    read_ahead: Option<(Identifier, Result<TemporalHistoryOutcome, TemporalError>)>,
    /// The Entities of the page rendered from their merged instances instead.
    rendered_merged: Vec<Identifier>,
    /// The types of each Entity of the page.
    entity_types: HashMap<Identifier, Vec<EntityTypeName>>,
    /// The query the page answers.
    compiled: CompiledTemporalQuery,
    /// What an Entity of the page no history was read of stands for.
    emptied: EmptiedEntity,
    /// The Entities that could not be read or rendered, each left out.
    warnings: Vec<TemporalQueryWarning>,
    /// The number of matches, when the request asked for it.
    total_count: Option<i64>,
    /// Whether the matches continue past the page.
    reach: PageReach,
    /// The number of Entities the page selected.
    members: usize,
    /// The common cut the page is answered at; `None` when no stream of it is
    /// cut.
    cutting: Option<PageCutting>,
    /// The attributes the cut left unread of each Entity, or the failure that
    /// keeps an Entity from rendering whatever its history reads back as.
    unread: UnreadAttributes,
    /// The timing of the query the page answers, recorded once the page has
    /// ended, failed or been dropped before either; `None` until it is set.
    pub(crate) timing: Option<OpenOperation>,
}

impl StreamedTemporalPage {
    /// The page `selected` names, its Entities' histories arriving through
    /// `history`, answered at `cutting` beside what `unread` holds of each
    /// Entity.
    pub(crate) fn new(
        history: HistoryStream,
        compiled: CompiledTemporalQuery,
        selected: SelectedPage,
        cutting: Option<PageCutting>,
        unread: UnreadAttributes,
    ) -> StreamedTemporalPage {
        let SelectedPage {
            entity_ids,
            rendered_merged,
            entity_types,
            total_count,
            reach,
        } = selected;
        StreamedTemporalPage {
            history: history.fuse(),
            members: entity_ids.len(),
            pending: entity_ids.into(),
            read_ahead: None,
            rendered_merged,
            entity_types,
            emptied: EmptiedEntity::of(&compiled),
            compiled,
            warnings: Vec::new(),
            total_count,
            reach,
            cutting,
            unread,
            timing: None,
        }
    }

    /// The range the response reports, `None` when the page is complete
    /// (clause 6.3.10). It is settled before the first Entity is read.
    #[must_use]
    pub fn range(&self) -> Option<TemporalRange> {
        self.cutting.as_ref().map(|cutting| cutting.range)
    }

    /// The number of matches, when the request asked for it (clause 6.3.13).
    #[must_use]
    pub const fn total_count(&self) -> Option<i64> {
        self.total_count
    }

    /// Whether the matches continue past the page (clause 5.5.9.1).
    #[must_use]
    pub const fn reach(&self) -> PageReach {
        self.reach
    }

    /// The number of Entities the page selected: the most it answers with, for
    /// one deleted after it was selected, or one that cannot be read, is left
    /// out.
    #[must_use]
    pub const fn members(&self) -> usize {
        self.members
    }

    /// The request's clause 4.21 projection, expanded.
    #[must_use]
    pub const fn projection(&self) -> &ExpandedProjection {
        &self.compiled.projection
    }

    /// The Entities left out so far because they could not be read or
    /// rendered.
    #[must_use]
    pub fn warnings(&self) -> &[TemporalQueryWarning] {
        &self.warnings
    }

    /// The history of the next Entity the page answers with, or `None` once
    /// the page has ended.
    ///
    /// An Entity the window selects no history of is left out, unless `q`, the
    /// geo-query, `datasetId` or the projection emptied it after its selection
    /// (clauses 5.7.4.4 and 5.7.4.5); one whose history does not read back or
    /// render is left out with a warning.
    ///
    /// # Errors
    ///
    /// Returns [`TemporalError`] when the read of the page fails.
    pub async fn next_entity(&mut self) -> Result<Option<TemporalHistory>, TemporalError> {
        let next = self.next_answered().await;
        if matches!(next, Ok(None) | Err(_))
            && let Some(timing) = &mut self.timing
        {
            timing.finish(Outcome::of(&next));
        }
        next
    }

    /// The history of the next Entity the page answers with.
    ///
    /// # Errors
    ///
    /// As for [`StreamedTemporalPage::next_entity`].
    async fn next_answered(&mut self) -> Result<Option<TemporalHistory>, TemporalError> {
        while let Some(entity_id) = self.pending.pop_front() {
            if self.read_ahead.is_none() {
                self.read_ahead = self.history.try_next().await?;
            }
            let answer = self.read_ahead.take_if(|(read, _)| *read == entity_id).map(|(_, answer)| answer);
            let unread = self.unread.remove(&entity_id);
            let cut = self.cutting.as_ref().map(|cutting| cutting.cut);
            let settled = match history_page(entity_id, answer).and_then(|page| page.beside_unread(unread)) {
                Ok(page) => {
                    let entity_types = self.entity_types.get(&page.entity_id).map_or_default(Vec::as_slice);
                    // clone: the page is moved into the render, and a failure still names its entity.
                    let entity_id = page.entity_id.clone();
                    let outcome = render_history_page(page, entity_types, &self.compiled, cut);
                    settle_entity(entity_id, outcome, &mut self.warnings)?
                }
                Err(UnreadEntity { entity_id, error }) => settle_entity(entity_id, Err(*error), &mut self.warnings)?,
            };
            if let Some(rendered) = settled.filter(|rendered| answers(rendered, self.emptied)) {
                return Ok(Some(rendered.history));
            }
        }
        Ok(None)
    }

    /// The page with every Entity it answers with read and rendered.
    ///
    /// # Errors
    ///
    /// As for [`StreamedTemporalPage::next_entity`].
    async fn collected(mut self: Box<StreamedTemporalPage>) -> Result<TemporalQueryResult, TemporalError> {
        let mut entities = Vec::with_capacity(self.pending.len());
        while let Some(history) = self.next_entity().await? {
            entities.push(history);
        }
        let range = self.range();
        Ok(TemporalQueryResult {
            entities,
            rendered_merged: self.rendered_merged,
            total_count: self.total_count,
            reach: self.reach,
            any_truncated: range.is_some(),
            range,
            warnings: self.warnings,
            refused: Vec::new(),
            page: self.compiled.instances.page,
            projection: self.compiled.projection,
        })
    }
}

/// Why a streamed page could not be written whole.
#[derive(Debug, Error)]
pub enum StreamedPageFailure<E> {
    /// The page could not be read, or an Entity of it not compacted.
    #[error(transparent)]
    Read(#[from] TemporalError),
    /// The writer refused an Entity.
    #[error(transparent)]
    Write(E),
}

impl TemporalService {
    /// Hand every Entity `page` answers with to `write`, compacted under
    /// `context` with the system times `system_times` keeps (clause 5.7.3),
    /// beside the request's clause 4.21 projection, each before the next is
    /// read.
    ///
    /// # Errors
    ///
    /// Returns [`StreamedPageFailure::Read`] when the page cannot be read or an
    /// Entity not compacted, and [`StreamedPageFailure::Write`] with the
    /// refusal of `write`, which ends the page there.
    pub async fn write_streamed_page<E>(
        &self,
        page: &mut StreamedTemporalPage,
        context: &ContextSpec,
        system_times: SysAttrsInclusion,
        mut write: impl FnMut(&TemporalBody, &ExpandedProjection) -> Result<(), E>,
    ) -> Result<(), StreamedPageFailure<E>> {
        let compactor = self.engine().compactor(context);
        let compactor = EntityCompactor::new(&compactor);
        while let Some(history) = page.next_entity().await? {
            let body = compact_history(&compactor, history, system_times).await?;
            write(&body, page.projection()).map_err(StreamedPageFailure::Write)?;
        }
        Ok(())
    }
}
