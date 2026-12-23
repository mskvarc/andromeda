//! The page a temporal query answers with, cut from the merged history.
//!
//! Clause 5.5.9 cuts the requested window from the merged collection once
//! context sources contribute, rather than from the local rows.

use crate::temporal::{
    TemporalQueryParameters,
    query::unread_here::{missing_from, unread_on_page},
};
use andromeda_http_response::unreadable_entity_warning::UnreadableEntity;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_ngsi_ld_query::{count_policy::CountPolicy, page_reach::PageReach, page_window::PageWindow};

/// Bound the merged history and cut the requested page from it, together
/// with whether the merged collection continues past it.
///
/// Clause 5.7.4.4: `lastN` bounds the instances of the aggregated history, so
/// it is applied once more over the merged entities. Each holder bounded only
/// its own part, and none bounded an entity gathered whole, whose instances
/// are narrowed first. Clause 5.5.9 then takes the page from the merged collection
/// rather than from the local rows, and clause 6.3.13 counts the merged
/// matches rather than the page.
///
/// The merge holds the local rows and then what each source answered, in
/// arrival order, and paging needs one deterministic order: the default `id`
/// order the local store pages in, byte-wise as the store collates
/// identifiers. No other order reaches this point, because clause 5.7.4.4
/// refuses an ordering on a query not limited to the local scope. The window
/// is the one the client asked for, by offset or by cursor alike.
fn merged_page(entities: Vec<TemporalHistory>, params: &TemporalQueryParameters, window: &PageWindow, count: CountPolicy, unread: Vec<Identifier>) -> CutPage {
    let mut bounded = entities;
    if let Some(last_n) = params.last_n {
        let timeproperty = params.timeproperty_or_default();
        for entity in &mut bounded {
            entity.keep_last(timeproperty, last_n);
        }
    }
    bounded.sort_by(|left, right| identifier_key(left).cmp(identifier_key(right)));
    let bounded = bounded;
    let total = match count {
        CountPolicy::Emit => Some(bounded.len()),
        CountPolicy::Omit => None,
    };
    // A `limit` of 0 asks for the count alone (clause 6.3.10), so its page
    // misses no entity.
    let named = !unread.is_empty() && window.limit > 0;
    let ordered: Vec<Identifier> = if named {
        // clone: the entities move into the page the unread ones are placed beside
        bounded.iter().filter_map(TemporalHistory::id).cloned().collect()
    } else {
        Vec::new()
    };
    let (entities, reach) = window.cut_settled(bounded, identifier_key);
    CutPage {
        unread: if named { unread_on_page(unread, &ordered, &entities) } else { Vec::new() },
        entities,
        total,
        reach,
    }
}

/// The identifier a merged temporal entity is ordered by; one that names none
/// has the empty key and sorts first.
fn identifier_key(entity: &TemporalHistory) -> &str {
    entity.id().map_or("", Identifier::as_str)
}

/// What the page cut of a temporal query reads once the context sources have
/// answered.
#[derive(Clone, Copy)]
pub(crate) struct MergedPageCut<'page> {
    /// The page window withheld while the merge was pending, absent when no
    /// source contributed and the local query already cut the page.
    pub(crate) window: Option<&'page PageWindow>,
    /// Whether the client asked for the total of the merged collection
    /// (clause 6.3.13).
    pub(crate) count: CountPolicy,
    /// The match count the local read reported, which stands when no page was
    /// withheld.
    pub(crate) local_total: Option<usize>,
    /// Whether the local read continues past its page, which stands when no
    /// page was withheld.
    pub(crate) local_reach: PageReach,
}

/// The page the client asked for, cut from the merged collection.
pub(crate) struct CutPage {
    /// The entities of the page.
    pub(crate) entities: Vec<TemporalHistory>,
    /// The number of matches, when the client asked for it.
    pub(crate) total: Option<usize>,
    /// Whether the collection continues past the page.
    pub(crate) reach: PageReach,
    /// What the page misses of the entities whose history stored here does not
    /// read back.
    pub(crate) unread: Vec<UnreadableEntity>,
}

/// Cut the page the client asked for from the merged collection, the entities
/// of `unread`, whose history stored here does not read back, named where the
/// page would have held them.
///
/// Without a merge the store read the page itself, and met only those.
pub(crate) fn cut_merged_page(
    merged_entities: Vec<TemporalHistory>,
    cut: MergedPageCut<'_>,
    params: &TemporalQueryParameters,
    unread: Vec<Identifier>,
) -> CutPage {
    let MergedPageCut {
        window,
        count,
        local_total,
        local_reach,
    } = cut;
    match window {
        Some(window) => merged_page(merged_entities, params, window, count, unread),
        None => CutPage {
            unread: unread.into_iter().map(|id| missing_from(id, &merged_entities)).collect(),
            entities: merged_entities,
            total: local_total,
            reach: local_reach,
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{
            TemporalQueryParameters,
            query::merged_page::{CutPage, MergedPageCut, cut_merged_page},
        },
        test_history::held_history,
    };
    use andromeda_ngsi_ld_lexicon::{time::rendering::instant_text, time_prop::TimeProp};
    use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        cursor::PageCursor,
        page_reach::PageReach,
        page_window::{PageStart, PageWindow},
    };
    use sonic_rs::json;
    use std::num::NonZeroU32;

    /// An entity whose `speed` was observed once a day for five days.
    async fn observed_daily(id: &str) -> TemporalHistory {
        let speed: Vec<_> = (1..=5)
            .map(|day| json!({"type": "Property", "value": day, "observedAt": format!("2024-01-0{day}T00:00:00Z")}))
            .collect();
        held_history(json!({"id": id, "type": "Vehicle", "https://example.com/speed": speed})).await
    }

    /// Clause 5.7.4.4: `lastN` bounds the instances of the merged
    /// history, keeping the most recent ones, and every response lists its
    /// instances oldest first.
    #[tokio::test]
    async fn last_n_after_merge_keeps_ascending_order() {
        let params = TemporalQueryParameters {
            last_n: NonZeroU32::new(3),
            ..TemporalQueryParameters::default()
        };
        let window = PageWindow::unbounded();
        let CutPage { entities: page, total, .. } = cut_merged_page(
            vec![observed_daily("urn:ngsi-ld:Vehicle:2").await, observed_daily("urn:ngsi-ld:Vehicle:1").await],
            MergedPageCut {
                window: Some(&window),
                count: CountPolicy::Emit,
                local_total: None,
                local_reach: PageReach::Exhausted,
            },
            &params,
            Vec::new(),
        );
        assert_eq!(total, Some(2));
        assert_eq!(
            page.iter().filter_map(|entity| entity.id().map(ToString::to_string)).collect::<Vec<_>>(),
            vec!["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:2"]
        );
        for entity in &page {
            let TemporalHistory::Instances(document) = entity else {
                panic!("a history of instances");
            };
            let days: Vec<_> = document
                .instances()
                .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed))
                .collect();
            assert_eq!(days.len(), 3);
            assert!(days.windows(2).all(|pair| pair[0] < pair[1]), "{days:?}");
            assert_eq!(instant_text(days[2]), "2024-01-05T00:00:00Z");
        }
    }

    /// Clause 4.18: a Scope holds over a span and `lastN` counts instants, so
    /// each entity keeps one speed and every Scope it was in, one no other
    /// holder has a part of included.
    #[tokio::test]
    async fn last_n_after_merge_keeps_the_scope_whole() {
        let params = TemporalQueryParameters {
            last_n: Some(NonZeroU32::MIN),
            ..TemporalQueryParameters::default()
        };
        let scoped = |id: &'static str| async move {
            held_history(json!({
                "id": id,
                "type": "Vehicle",
                "https://example.com/speed": [
                    {"type": "Property", "value": 1, "observedAt": "2024-01-02T00:00:00Z"},
                    {"type": "Property", "value": 2, "observedAt": "2024-01-03T00:00:00Z"}
                ],
                "scope": [
                    {"type": "Property", "value": "/a", "observedAt": "2024-01-01T00:00:00Z"},
                    {"type": "Property", "value": "/b", "observedAt": "2024-01-04T00:00:00Z"}
                ]
            }))
            .await
        };
        let window = PageWindow::unbounded();
        let cut = MergedPageCut {
            window: Some(&window),
            count: CountPolicy::Omit,
            local_total: None,
            local_reach: PageReach::Exhausted,
        };
        let merged = vec![scoped("urn:ngsi-ld:Vehicle:1").await, scoped("urn:ngsi-ld:Vehicle:2").await];
        let CutPage { entities: page, .. } = cut_merged_page(merged, cut, &params, Vec::new());
        for entity in &page {
            let TemporalHistory::Instances(document) = entity else {
                panic!("a history of instances");
            };
            let held: Vec<_> = document
                .instances()
                .filter_map(|(_, instance)| instance.instant_on(TimeProp::Observed).map(instant_text))
                .collect();
            assert_eq!(held, ["2024-01-01T00:00:00Z", "2024-01-04T00:00:00Z", "2024-01-03T00:00:00Z"]);
        }
    }

    /// Clause 5.5.9.1: a backward page over the merged collection that holds
    /// its first entities has no previous elements, however full it is.
    #[tokio::test]
    async fn a_backward_merged_page_holding_the_first_entities_is_exhausted() {
        let window = PageWindow {
            limit: 2,
            start: PageStart::Cursor(Some(PageCursor::Before("urn:ngsi-ld:Vehicle:3".parse().expect("valid URI")))),
        };
        let merged = vec![
            observed_daily("urn:ngsi-ld:Vehicle:2").await,
            observed_daily("urn:ngsi-ld:Vehicle:1").await,
            observed_daily("urn:ngsi-ld:Vehicle:3").await,
        ];
        let cut = MergedPageCut {
            window: Some(&window),
            count: CountPolicy::Omit,
            local_total: None,
            local_reach: PageReach::Continues,
        };
        let CutPage { entities: page, reach, .. } = cut_merged_page(merged, cut, &TemporalQueryParameters::default(), Vec::new());
        assert_eq!(page.len(), 2);
        assert_eq!(reach, PageReach::Exhausted);
    }
}
