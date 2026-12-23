use crate::{
    temporal::{
        TemporalQueryParameters,
        query::{forwarding::ForwardedHistory, source_periods::ends_of_sources},
    },
    test_history::{held_aggregates, held_history},
};
use andromeda_federation::{
    outcome::ForwardedTemporalEntities,
    partial_page::PartialPage,
    result_budget::{ResultBudget, ResultLimits},
};
use andromeda_ngsi_ld_model::{registration::forwarding_mode::ForwardingMode, temporal::temporal_history::TemporalHistory};
use sonic_rs::json;
use std::{collections::HashSet, num::NonZeroU32};

fn history(entity: TemporalHistory, partial_pages: Vec<PartialPage>) -> ForwardedHistory {
    ForwardedHistory {
        sources: vec![ForwardedTemporalEntities {
            registration_id: None,
            mode: ForwardingMode::Inclusive,
            entities: vec![entity],
            warnings: Vec::new(),
            linked_map: None,
            partial_pages,
        }],
        budget: ResultBudget::new(ResultLimits {
            distinct_entities: NonZeroU32::MIN,
            source_rows: NonZeroU32::MIN,
        }),
        refusing: Vec::new(),
        failing: Vec::new(),
        declined: None,
        unjudged: Vec::new(),
        undecided: HashSet::new(),
        past_the_cut: Vec::new(),
        latest_instants: None,
    }
}

/// A query that names its end or a period keeps the periods it is answered
/// with, and so does an answer that stops short of the window.
#[tokio::test]
async fn the_latest_instances_say_the_end_only_where_the_query_leaves_it_open() {
    let aggregated = held_aggregates(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T17:00:00Z"]]},
    }));
    let latest = held_history(json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T12:00:00Z"}],
    }))
    .await;
    let after = "timerel=after&timeAt=2024-01-01T00:00:00Z";
    let (whole, cut) = (Vec::new, || vec![PartialPage::Unranged]);
    for (params, first, second, known) in [
        (after.to_owned(), whole(), whole(), true),
        (format!("{after}&aggrPeriodDuration=PT0S"), whole(), whole(), true),
        (format!("{after}&aggrPeriodDuration=PT1H"), whole(), whole(), false),
        ("timerel=before&timeAt=2024-01-02T00:00:00Z".to_owned(), whole(), whole(), false),
        (
            "timerel=between&timeAt=2024-01-01T00:00:00Z&endTimeAt=2024-01-02T00:00:00Z".to_owned(),
            whole(),
            whole(),
            false,
        ),
        (after.to_owned(), cut(), whole(), false),
        (after.to_owned(), whole(), cut(), false),
    ] {
        let query: TemporalQueryParameters = serde_urlencoded::from_str(&params).expect("a valid temporal query");
        let known_ends = ends_of_sources(&query, &history(aggregated.clone(), first), &history(latest.clone(), second));
        pretty_assertions::assert_eq!(known_ends.is_some(), known, "{params}");
    }
}
