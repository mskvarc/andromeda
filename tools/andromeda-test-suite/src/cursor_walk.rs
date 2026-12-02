//! The first page of a cursor walk (clause 5.5.9.1): a broker on its defaults pages a request that names neither
//! `offset` nor `cursor` by offset, and an empty `cursor=`, a parameter no operation writes, starts a walk by
//! Andromeda's opaque cursor. The answer is read through the operation the request was started from, so the page and
//! the pointers it offers are the typed ones.

use crate::{broker::BrokerClient, unchecked_outcome::read_as};
use ngsi_ld::{
    client::{ClientError, ReqwestError},
    http::{
        Page,
        RequestError,
        ResponseError,
        ResponseHead,
        UncheckedRequest,
        operation::{Operation, QueryEntities, ResultsCount},
    },
    model::{Entity, EntityId, Output},
};

/// Why the first page of a cursor walk could not be read.
#[derive(Debug, thiserror::Error)]
pub enum CursorWalkError {
    /// The operation refuses its parameters, or the call fails or is refused.
    #[error(transparent)]
    Client(#[from] ClientError<ReqwestError>),
    /// The request with the cursor is not a URI.
    #[error(transparent)]
    Request(#[from] RequestError),
    /// The answer is not a success the operation defines.
    #[error(transparent)]
    Response(#[from] ResponseError),
}

/// The first page of a cursor walk and the header fields it came with.
#[derive(Debug)]
pub struct CursorStart<T> {
    /// The header fields of the answer, its `Link` among them.
    pub head: ResponseHead,
    /// The page, read through the operation.
    pub page: T,
}

/// The request `operation` writes on `client`, with the empty `cursor` that starts a walk added last.
fn started<O: Operation>(client: &BrokerClient, operation: &O) -> Result<UncheckedRequest, CursorWalkError> {
    Ok(client.unchecked(operation)?.undefined_query_parameter("cursor", "")?)
}

/// The first page of the cursor walk of `operation` on `client`, on the client's tenant and with its `Accept`.
///
/// # Errors
///
/// Returns [`CursorWalkError`] when the request cannot be written or sent, the broker refuses it, or the answer is not
/// a page of the operation.
pub async fn first_page<O: Operation + Sync>(client: &BrokerClient, operation: &O) -> Result<CursorStart<O::Outcome>, CursorWalkError> {
    let request = started(client, operation)?;
    // clone: sending consumes the request the answer is read against
    let sent = request.as_request().clone();
    let answer = client.send_unchecked(request).await?;
    // clone: reading the page consumes the answer the fields came with
    let head = ResponseHead::new(answer.headers().clone());
    let page = read_as(operation, &sent, answer)?;
    Ok(CursorStart { head, page })
}

/// Every Entity the cursor walk of `operation` on `client` answers, from its first page by next links to its last, in
/// the order the pages give them.
///
/// # Errors
///
/// Returns [`CursorWalkError`] when a page cannot be written or sent, the broker refuses it, or the answer is not a
/// page of the operation.
pub async fn walked_entities<O: Operation<Outcome = Page<Entity<Output>>> + Sync>(
    client: &BrokerClient,
    operation: &O,
) -> Result<Vec<Entity<Output>>, CursorWalkError> {
    Ok(walked_pages(client, operation).await?.into_iter().flatten().collect())
}

/// The pages of the cursor walk of `operation` on `client`, from its first by next links to the one that links no
/// next page, each with the Entities it gives in its order.
///
/// # Errors
///
/// Returns [`CursorWalkError`] when a page cannot be written or sent, the broker refuses it, or the answer is not a
/// page of the operation.
pub async fn walked_pages<O: Operation<Outcome = Page<Entity<Output>>> + Sync>(
    client: &BrokerClient,
    operation: &O,
) -> Result<Vec<Vec<Entity<Output>>>, CursorWalkError> {
    let mut page = first_page(client, operation).await?.page;
    let mut walked = Vec::new();
    loop {
        let next = match page.next_page() {
            Some(request) => Some(client.send(&request).await?),
            None => None,
        };
        walked.push(page.into_items());
        match next {
            Some(next) => page = next,
            None => return Ok(walked),
        }
    }
}

/// The identifiers of `entities`, in their order.
#[must_use]
pub fn entity_ids(entities: &[Entity<Output>]) -> Vec<EntityId> {
    entities.iter().map(|entity| entity.id.clone()).collect()
}

/// The identifiers of the pages one query answers, by offset and by cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedIds {
    /// The page at each offset asked for, in turn, up to the first holding fewer Entities than the query's limit.
    pub by_offset: Vec<Vec<EntityId>>,
    /// The pages of the cursor walk from an empty `cursor`, from its first to the one that links no next page.
    pub by_cursor: Vec<Vec<EntityId>>,
}

/// The identifiers of the pages `operation` answers on `client`: the page at each of `offsets` in turn, the
/// operation's own offset replaced, until one holds fewer Entities than the operation's limit, and then the pages of
/// its cursor walk ([`walked_pages`]).
///
/// # Errors
///
/// Returns [`CursorWalkError`] when a page cannot be written or sent, the broker refuses it, or the answer is not a
/// page of the operation.
pub async fn paged_ids<'a, F>(
    client: &BrokerClient,
    operation: &QueryEntities<'a, F>,
    offsets: impl IntoIterator<Item = u32>,
) -> Result<PagedIds, CursorWalkError>
where
    QueryEntities<'a, F>: Operation<Outcome = Page<Entity<Output>>> + Clone + Sync,
{
    let full = operation.limit.and_then(|limit| usize::try_from(limit).ok());
    let mut by_offset = Vec::new();
    for offset in offsets {
        // clone: each page is the operation at an offset of its own
        let mut at = operation.clone();
        at.offset = Some(offset);
        let page = entity_ids(client.send(&at).await?.items());
        let last = full.is_none_or(|full| page.len() < full);
        by_offset.push(page);
        if last {
            break;
        }
    }
    let by_cursor = walked_pages(client, operation).await?.iter().map(|page| entity_ids(page)).collect();
    Ok(PagedIds { by_offset, by_cursor })
}

/// The limit of the counted page of [`counted_pages`], above every match the queries that read it answer.
const COUNTED_LIMIT: u32 = 1_000;

/// The identifiers of the pages one query answers: the counted page, which holds every match, and the pages of the
/// query's own limit by offset and by cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountedPages {
    /// The identifiers of the page of `count=true` and a limit of 1 000 from the first match.
    pub counted: Vec<EntityId>,
    /// The total that page reports.
    pub total: Option<u64>,
    /// The pages of the query's own limit, by offset and by cursor.
    pub paged: PagedIds,
}

/// The identifiers of the pages `operation` answers on `client`: the page of `count=true` and a limit of 1 000 from the
/// first match, and then the pages [`paged_ids`] reads at `offsets` and by cursor.
///
/// # Errors
///
/// Returns [`CursorWalkError`] when a page cannot be written or sent, the broker refuses it, or the answer is not a
/// page of the operation.
pub async fn counted_pages<'a, F>(
    client: &BrokerClient,
    operation: &QueryEntities<'a, F>,
    offsets: impl IntoIterator<Item = u32>,
) -> Result<CountedPages, CursorWalkError>
where
    QueryEntities<'a, F>: Operation<Outcome = Page<Entity<Output>>> + Clone + Sync,
{
    // clone: the counted page is the operation with a limit, an offset and a count of its own
    let mut whole = operation.clone();
    whole.limit = Some(COUNTED_LIMIT);
    whole.offset = None;
    whole.count = ResultsCount::Include;
    let counted = client.send(&whole).await?;
    Ok(CountedPages {
        counted: entity_ids(counted.items()),
        total: counted.total(),
        paged: paged_ids(client, operation, offsets).await?,
    })
}

#[cfg(test)]
mod tests {
    use crate::{broker::client_at, cursor_walk::started};
    use googletest::prelude::*;
    use ngsi_ld::{http::operation::QuerySubscriptions, subscription::EntitySubscription};
    use url::Url;

    #[gtest]
    fn a_walk_starts_with_an_empty_cursor_after_the_parameters_of_the_operation() -> Result<()> {
        let client = client_at(Url::parse("http://broker.test/ngsi-ld/v1/")?)?;
        let query = QuerySubscriptions::builder().kind(EntitySubscription).limit(2).build();
        let request = started(&client, &query)?;
        verify_that!(
            request.as_request().uri().to_string(),
            eq("http://broker.test/ngsi-ld/v1/subscriptions?limit=2&cursor=")
        )
    }
}
