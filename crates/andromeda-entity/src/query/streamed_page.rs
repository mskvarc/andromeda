//! Answering a page of a clause 5.7.2 entity query one Entity at a time.
//!
//! The Entities of the page's kept heads arrive one at a time; each is
//! compacted under the request context, given the names its representation
//! uses, and handed to the caller's writer before the next is compacted, so one
//! compacted Entity is held at a time. The query is timed from its compilation
//! to its last Entity; a page refused part way, or dropped, records its query
//! as failed.

use crate::{
    error::EntityError,
    port::{retrieved_entity::RetrievedEntity, stored_entry::StoredEntry},
    query::{
        EntityQueryService,
        answer_list::AnswerList,
        entity_versions::{VersionCompaction, VersionRead, held_version},
        local_read::LocalRead,
        simplified_names::apply_simplified_names,
    },
};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_query::entity::compiled::CompiledEntityQuery;
use andromeda_telemetry::{
    entity::{self, EntityOperation},
    operation::{OpenOperation, Outcome},
};
use chrono::Utc;
use futures::{Stream, TryStreamExt};
use std::{pin::pin, sync::Arc};
use thiserror::Error;

/// An entity query whose page is answered one Entity at a time: its compiled
/// query, timed until its page has been written.
#[derive(Debug)]
pub struct StreamedEntityQuery {
    /// The compiled query the page answers.
    compiled: Arc<CompiledEntityQuery>,
    /// The timing of the query.
    timing: OpenOperation,
}

impl StreamedEntityQuery {
    /// The compiled query the page answers.
    #[must_use]
    pub const fn compiled(&self) -> &Arc<CompiledEntityQuery> {
        &self.compiled
    }
}

/// Whether the query's `attrs`, `pick` or `omit` list is applied again to
/// each Entity at the instant it is answered.
///
/// A query whose context sources answered merges their answers into the page
/// and applies the list to the merge (clauses 4.21 and 5.7.2): an attribute
/// whose every instance expired by then is not one the answered Entity
/// carries (clause 4.22), and an Entity that keeps no member is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerListing {
    /// Each Entity is answered as the store narrowed it.
    AsStored,
    /// The list is applied again when each Entity is answered.
    AtAnswer,
}

/// How each Entity of a page answered one at a time is written.
#[derive(Debug, Clone, Copy)]
pub struct StreamedEntityWriting<'a> {
    /// How each Entity is read for its representation.
    pub read: VersionRead<'a>,
    /// The request context each Entity is compacted under.
    pub context: &'a ContextSpec,
    /// The names the simplified representation renders, when it is asked for
    /// (clause 4.5.4).
    pub names: Option<&'a NameCompaction>,
    /// Whether the query's list is applied again as each Entity is answered.
    pub listing: AnswerListing,
}

/// Why a page answered one Entity at a time could not be written whole.
#[derive(Debug, Error)]
pub enum EntityPageFailure<E> {
    /// The page could not be read, or an Entity of it not compacted or named.
    #[error(transparent)]
    Read(#[from] EntityError),
    /// The writer refused an Entity.
    #[error(transparent)]
    Write(E),
}

impl EntityQueryService {
    /// Compile the query `read` runs for a page answered one Entity at a
    /// time, starting its timing.
    ///
    /// # Errors
    ///
    /// As for [`EntityQueryService::compiled_read`].
    pub async fn open_streamed_query(&self, read: LocalRead<'_>) -> Result<StreamedEntityQuery, EntityError> {
        let timing = OpenOperation::of(entity::start(EntityOperation::Query));
        let compiled = self.compiled_read(read).await?;
        Ok(StreamedEntityQuery { compiled, timing })
    }

    /// Hand every Entity `entries` reads for `query` to `write`, as `writing`
    /// says, each before the next is compacted, and answer the identifiers of the
    /// matching Entities whose stored rows no longer read back.
    ///
    /// # Errors
    ///
    /// Returns [`EntityPageFailure::Read`] when the page cannot be read or an
    /// Entity not compacted or named, and [`EntityPageFailure::Write`] with
    /// the refusal of `write`, which ends the page there.
    pub async fn write_streamed_page<E>(
        &self,
        query: StreamedEntityQuery,
        entries: impl Stream<Item = Result<StoredEntry<RetrievedEntity>, EntityError>>,
        writing: StreamedEntityWriting<'_>,
        mut write: impl FnMut(&Entity) -> Result<(), E>,
    ) -> Result<Vec<Identifier>, EntityPageFailure<E>> {
        let StreamedEntityQuery { compiled, mut timing } = query;
        let compactor = self.engine().compactor(writing.context);
        let compaction = VersionCompaction::new(&compactor, &writing.read);
        let list = AnswerList::of(&compiled);
        let mut entries = pin!(entries);
        let mut unreadable = Vec::new();
        let written: Result<(), EntityPageFailure<E>> = async {
            while let Some(entry) = entries.try_next().await? {
                let version = match entry {
                    StoredEntry::Read(retrieved) => held_version(retrieved),
                    StoredEntry::Unreadable(id) => {
                        unreadable.push(id);
                        continue;
                    }
                };
                let answered = match writing.listing {
                    AnswerListing::AsStored => Some(version),
                    AnswerListing::AtAnswer => list.answered(vec![version], Utc::now()).pop(),
                };
                let Some(version) = answered else {
                    continue;
                };
                let mut entity = compaction.compact(&version).await?;
                if let Some(names) = writing.names {
                    apply_simplified_names(&mut entity, names)?;
                }
                write(&entity).map_err(EntityPageFailure::Write)?;
            }
            Ok(())
        }
        .await;
        timing.finish(Outcome::of(&written));
        written.map(|()| unreadable)
    }
}
