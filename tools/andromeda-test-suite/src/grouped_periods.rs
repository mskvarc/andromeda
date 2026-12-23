//! The periods a page of a grouped aggregation holds (the grouping extension), and where the page ends (clause
//! 6.3.10), for a test that reads a history page by page.

use bytes::Bytes;
use http::{Response, header::CONTENT_RANGE};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};
use thiserror::Error;

/// Why a page does not read as the periods of one Entity.
#[derive(Debug, Error)]
pub enum GroupedPageError {
    /// The body is not JSON.
    #[error("the page is not JSON: {0}")]
    NotJson(#[source] sonic_rs::Error),
    /// The body holds no such grouped aggregates.
    #[error("the page does not hold the method of the attribute by group")]
    NoGroups,
    /// The answer names no range, or one without an end.
    #[error("the page names no range it ends at")]
    NoRange,
}

/// The group and the start of every period the `method` of `attribute` holds for the first Entity of `page`, in the order
/// of the page.
///
/// # Errors
///
/// Returns [`GroupedPageError`] when the page is not JSON or holds no such grouped aggregates.
pub fn grouped_periods(page: &Response<Bytes>, attribute: &str, method: &str) -> Result<Vec<(String, String)>, GroupedPageError> {
    let document: Value = sonic_rs::from_slice(page.body()).map_err(GroupedPageError::NotJson)?;
    let entity = document.as_array().map_or(Some(&document), |entities| entities.first());
    let groups = entity
        .and_then(|entity| entity.get(attribute))
        .and_then(|attribute| attribute.get(method))
        .and_then(Value::as_object)
        .ok_or(GroupedPageError::NoGroups)?;
    Ok(groups
        .iter()
        .flat_map(|(group, triples)| {
            let starts = triples.as_array().into_iter().flat_map(|triples| triples.iter());
            starts.filter_map(move |triple| Some((group.to_owned(), triple.get(1)?.as_str()?.to_owned())))
        })
        .collect())
}

/// The instant the `Content-Range` of `page` ends at, which the next page opens at when it ends on a period.
///
/// # Errors
///
/// Returns [`GroupedPageError::NoRange`] when the page names no range.
pub fn range_end(page: &Response<Bytes>) -> Result<String, GroupedPageError> {
    // Both instants are written `YYYY-MM-DDTHH:MM:SSZ`, so the `Z-` between them ends the first.
    page.headers()
        .get(CONTENT_RANGE)
        .and_then(|range| range.to_str().ok())
        .and_then(|range| range.split_once("Z-"))
        .and_then(|(_, rest)| rest.split_once('/'))
        .map(|(end, _)| end.to_owned())
        .ok_or(GroupedPageError::NoRange)
}

#[cfg(test)]
mod tests {
    use crate::grouped_periods::{grouped_periods, range_end};
    use bytes::Bytes;
    use googletest::prelude::*;
    use http::{Response, header::CONTENT_RANGE};

    #[gtest]
    fn the_periods_of_every_group_are_read_and_the_range_ends_the_page() -> Result<()> {
        let page = Response::builder()
            .header(CONTENT_RANGE, "DateTime 2026-01-01T00:00:00Z-2026-01-01T02:00:00Z/*")
            .body(Bytes::from_static(
                br#"[{"id":"urn:ngsi-ld:Room:1","speed":{"avg":{"north":[[1,"2026-01-01T00:00:00Z","b"]],"south":[[2,"2026-01-01T01:00:00Z","c"]]}}}]"#,
            ))?;
        let periods = grouped_periods(&page, "speed", "avg")?;
        expect_that!(
            periods,
            elements_are![
                eq(&("north".to_owned(), "2026-01-01T00:00:00Z".to_owned())),
                eq(&("south".to_owned(), "2026-01-01T01:00:00Z".to_owned()))
            ]
        );
        expect_that!(range_end(&page)?, eq("2026-01-01T02:00:00Z"));
        expect_that!(grouped_periods(&page, "zone", "avg"), err(anything()));
        Ok(())
    }
}
