//! An in-memory Context Registry store for tests that need no database, and
//! the URL root the entries of such tests are served under.

use crate::{
    context_page::ContextPage,
    creation_kind::ContextCreationKind,
    detail_level::ContextDetailLevel,
    fetched_context::FetchedContext,
    hosted_context_locator::HostedContextLocator,
    insertion::ContextInsertion,
    list_query::ContextListQuery,
    listed_contexts::ListedContexts,
    mutation::ContextMutation,
    service::ContextRegistryService,
    store::{ContextRegistryFuture, context_entries::ContextEntries, context_entry_upkeep::ContextEntryUpkeep},
    stored_context::StoredContext,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_cache::DownloadedContext, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, ngsi_ld_urn::JsonLdContextId};
use andromeda_ngsi_ld_model::jsonld_context::ContextKind;
use andromeda_ngsi_ld_query::page_reach::PageReach;
use iri_rs::IriBuf;
use std::sync::{Arc, RwLock};
use url::Url;

/// Serves every entry under `https://broker.example/<identifier>`.
pub(super) struct BrokerRoot;

impl HostedContextLocator for BrokerRoot {
    fn serving_url(&self, identifier: &JsonLdContextId) -> Url {
        let mut url = Url::parse("https://broker.example/").expect("a URL");
        url.set_path(identifier.as_ref());
        url
    }
}

/// One stored row: its identifier, kind, source and document.
pub(super) struct Row {
    /// The row's local identifier, as written.
    pub(super) identifier: String,
    /// The row's lifecycle kind.
    pub(super) kind: ContextKind,
    /// The URL a `Cached` row was downloaded from; `None` for every other kind.
    pub(super) source_url: Option<IriBuf>,
    /// The row's stored document.
    pub(super) payload: JsonLiteral,
}

/// A store holding its rows in memory, keyed by identifier alone.
#[derive(Default)]
pub(super) struct MemoryStore {
    rows: RwLock<Vec<Row>>,
}

impl MemoryStore {
    /// Hold `payload` under `identifier` as an entry of `kind`, as a client or
    /// an earlier broker run could have left it.
    pub(super) fn hold(&self, identifier: &JsonLdContextId, kind: ContextKind, payload: JsonLiteral) {
        self.rows.write().expect("the store lock").push(Row {
            identifier: identifier.to_string(),
            kind,
            source_url: None,
            payload,
        });
    }

    /// Hold `payload` under `identifier` as the `Cached` entry of a download
    /// from `source_url`.
    pub(super) fn hold_download(&self, identifier: &JsonLdContextId, source_url: IriBuf, payload: JsonLiteral) {
        self.rows.write().expect("the store lock").push(Row {
            identifier: identifier.to_string(),
            kind: ContextKind::Cached,
            source_url: Some(source_url),
            payload,
        });
    }

    /// How many rows the store holds.
    pub(super) fn len(&self) -> usize {
        self.rows.read().expect("the store lock").len()
    }

    /// The row held under `identifier`, projected by `read`.
    pub(super) fn read<T>(&self, identifier: &str, read: impl FnOnce(&Row) -> T) -> Option<T> {
        self.rows
            .read()
            .expect("the store lock")
            .iter()
            .find(|row| row.identifier == identifier)
            .map(read)
    }
}

impl ContextEntries for MemoryStore {
    fn insert<'a>(
        &'a self,
        identifier: &'a JsonLdContextId,
        payload: &'a JsonLiteral,
        _serving_url: &'a Url,
        kind: ContextCreationKind,
    ) -> ContextRegistryFuture<'a, ContextInsertion> {
        Box::pin(async move {
            if self.read(identifier.as_ref(), |_| ()).is_some() {
                return Ok(ContextInsertion::Occupied);
            }
            let kind = match kind {
                ContextCreationKind::Hosted => ContextKind::Hosted,
                ContextCreationKind::ImplicitlyCreated => ContextKind::ImplicitlyCreated,
            };
            self.hold(identifier, kind, payload.clone());
            Ok(ContextInsertion::Inserted)
        })
    }

    fn get<'a>(&'a self, identifier: &'a Identifier, _detail_level: ContextDetailLevel) -> ContextRegistryFuture<'a, Option<FetchedContext>> {
        Box::pin(async move { Ok(self.read(identifier.as_str(), |row| FetchedContext::Payload(row.payload.clone()))) })
    }

    fn lookup<'a>(&'a self, identifier: &'a Identifier) -> ContextRegistryFuture<'a, Option<StoredContext>> {
        Box::pin(async move {
            Ok(self.read(identifier.as_str(), |row| StoredContext {
                identifier: identifier.clone(),
                kind: row.kind.clone(),
                source_url: row.source_url.clone(),
            }))
        })
    }
}

impl ContextEntryUpkeep for MemoryStore {
    fn list<'a>(&'a self, _query: ContextListQuery<'a>) -> ContextRegistryFuture<'a, ContextPage> {
        Box::pin(async move {
            Ok(ContextPage {
                contexts: ListedContexts::Summary(Vec::new()),
                boundary: None,
                reach: PageReach::Exhausted,
            })
        })
    }

    fn record_access<'a>(&'a self, _identifier: &'a Identifier) -> ContextRegistryFuture<'a, ContextMutation> {
        Box::pin(async move { Ok(ContextMutation::Applied) })
    }

    fn delete<'a>(&'a self, identifier: &'a Identifier) -> ContextRegistryFuture<'a, ContextMutation> {
        Box::pin(async move {
            let mut rows = self.rows.write().expect("the store lock");
            let before = rows.len();
            rows.retain(|row| row.identifier != identifier.as_str());
            Ok(if rows.len() < before {
                ContextMutation::Applied
            } else {
                ContextMutation::Missing
            })
        })
    }

    fn replace_download<'a>(&'a self, identifier: &'a Identifier, download: &'a DownloadedContext) -> ContextRegistryFuture<'a, ContextMutation> {
        Box::pin(async move {
            let mut rows = self.rows.write().expect("the store lock");
            Ok(match rows.iter_mut().find(|row| row.identifier == identifier.as_str()) {
                Some(row) => {
                    row.payload = download.document.clone();
                    ContextMutation::Applied
                }
                None => ContextMutation::Missing,
            })
        })
    }
}

/// A service over `store`, with an engine that never reaches the network.
pub(super) fn service(store: &Arc<MemoryStore>) -> ContextRegistryService {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds");
    ContextRegistryService::new(
        Arc::clone(store) as Arc<dyn ContextEntries>,
        Arc::clone(store) as Arc<dyn ContextEntryUpkeep>,
        engine,
    )
}

/// A service over `store`, with an engine that downloads remote contexts.
pub(super) fn downloading_service(store: &Arc<MemoryStore>) -> ContextRegistryService {
    let engine = JsonLdEngine::builder().allow_remote(true).build().expect("the downloading engine builds");
    ContextRegistryService::new(
        Arc::clone(store) as Arc<dyn ContextEntries>,
        Arc::clone(store) as Arc<dyn ContextEntryUpkeep>,
        engine,
    )
}
