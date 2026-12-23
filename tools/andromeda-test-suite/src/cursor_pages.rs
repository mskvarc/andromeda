//! A Context Source whose every page names the next one by a cursor only it can read, as clause 5.5.9.2 lets a source
//! page in "a completely opaque way" (clauses 5.5.9.1 and 6.3.10).

use crate::{context_source::ContextSource, source_answer::linked_to_next, source_request::SourceRequest};
use googletest::prelude::*;
use http::Method;
use wiremock::ResponseTemplate;

/// Answers `first`, a request on `path` without a cursor, with the first of `pages`, and each further page to the cursor
/// the one before names. The last page names none. `name` tells these cursors from those of another answer.
///
/// # Errors
///
/// Returns an error when a `Link` cannot be written or the source does not serve yet.
pub async fn answer_by_cursor(source: &ContextSource, first: SourceRequest, path: &str, name: &str, pages: Vec<ResponseTemplate>) -> Result<()> {
    let last = pages.len().checked_sub(1).or_fail()?;
    for (index, page) in pages.into_iter().enumerate() {
        let request = if index == 0 {
            first.clone().without_query("cursor")
        } else {
            SourceRequest::new(Method::GET, path).query("cursor", format!("{name}-{index}"))
        };
        let answer = if index == last {
            page
        } else {
            linked_to_next(page, format!("{path}?cursor={name}-{}", index + 1).parse()?)?
        };
        source.answer_when(request, answer).await?;
    }
    Ok(())
}
