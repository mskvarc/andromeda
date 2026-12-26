//! Where the page several answers make together ends (clause 6.3.10).
//!
//! A source that answers part of the window names how far its answer reaches,
//! and the page is complete up to the answer that reaches least far. What a
//! source holds past that end is on the next page.

use crate::temporal::TemporalQueryParameters;
use andromeda_federation::outcome::ForwardedTemporalEntities;
use andromeda_ngsi_ld_lexicon::time_prop::TimeProp;
use andromeda_ngsi_ld_model::temporal::{period_bounds::PeriodBounds, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::{instance_page::PageDirection, window::TimeInterval};
use chrono::{DateTime, Utc};

/// The end of the page several answers make together, the nearest instant one
/// of them stopped short at (clause 6.3.10).
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageStop {
    /// The instant.
    at: DateTime<Utc>,
    /// The direction the page is read in.
    direction: PageDirection,
    /// The Temporal Property the instants are of.
    pub(super) timeproperty: TimeProp,
}

impl PageStop {
    /// Where the page of `params` ends that `answers` make; `None` where each
    /// answered the whole window or named no end.
    pub(crate) fn of<'a>(answers: impl IntoIterator<Item = &'a ForwardedTemporalEntities>, params: &TemporalQueryParameters) -> Option<PageStop> {
        let direction = params.last_n.map_or(PageDirection::Forward, |requested| PageDirection::Backward { requested });
        let ends = answers.into_iter().filter_map(|answer| answer.nearest_range_end(direction));
        let at = ends.reduce(|left, right| direction.nearer(left, right))?;
        Some(PageStop {
            at,
            direction,
            timeproperty: params.timeproperty_or_default(),
        })
    }

    /// The part of `interval` up to the end of the page, which is the boundary of
    /// a period; `None` where the page holds all of it, or none.
    pub(crate) fn part_of(self, interval: TimeInterval) -> Option<TimeInterval> {
        let opens_before = interval.opening().is_none_or(|opening| *opening < self.at);
        let closes_after = interval.closing().is_none_or(|closing| self.at < *closing);
        if !(opens_before && closes_after) {
            return None;
        }
        match self.direction {
            PageDirection::Forward => interval.preceding(self.at),
            PageDirection::Backward { .. } => Some(interval.resumed_at(self.at)),
        }
    }

    /// Whether `answer` stopped short at the end of the page.
    pub(crate) fn is_of(self, answer: &ForwardedTemporalEntities) -> bool {
        answer.nearest_range_end(self.direction) == Some(self.at)
    }

    /// Whether an aggregate of the period `span` may hold an instance past the end
    /// of the page. The instant a page read forwards ends at is on the next one,
    /// and one read backwards holds it (clause 6.3.10).
    pub(crate) fn is_passed_by(self, span: PeriodBounds) -> bool {
        match self.direction {
            PageDirection::Forward => span.end >= self.at,
            PageDirection::Backward { .. } => span.start < self.at,
        }
    }

    /// Whether an instance placed at `instant` lies past the end of the page.
    /// One at the end itself may be on the page.
    pub(super) fn leaves_out(self, instant: Option<DateTime<Utc>>) -> bool {
        instant.is_some_and(|instant| !self.direction.holds(self.at, instant))
    }

    /// What `latest` holds past the end of the page; `None` when it holds
    /// nothing there.
    pub(super) fn past(self, latest: &TemporalHistory) -> Option<TemporalHistory> {
        // clone: the instances also select their entity, whatever they lie past
        let mut document = latest.instances()?.clone();
        document.narrow_instances(|_, instance| self.leaves_out(instance.instant_on(self.timeproperty)));
        (document.instance_count() > 0).then_some(TemporalHistory::Instances(document))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        temporal::{TemporalQueryParameters, query::page_stop::PageStop},
        test_history::held_history,
    };
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_ngsi_ld_model::registration::forwarding_mode::ForwardingMode;
    use pct::form;
    use sonic_rs::json;

    /// Clause 6.3.10 leaves an instance past the end of a page to the next one,
    /// and one at the end may be on either.
    #[tokio::test]
    async fn an_instance_lies_past_the_page_beyond_its_end_in_the_direction_it_is_read() {
        let latest = held_history(json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [{"type": "Property", "value": 1, "observedAt": "2024-01-01T00:00:00Z"}],
        }))
        .await;
        for (end, params, past) in [
            ("2023-12-31T00:00:00Z", "", true),
            ("2024-01-01T00:00:00Z", "", false),
            ("2024-01-02T00:00:00Z", "lastN=2", true),
            ("2023-12-31T00:00:00Z", "lastN=2", false),
        ] {
            let params: TemporalQueryParameters = form::from_str(params).expect("a valid temporal query");
            let range = format!("DateTime 2023-01-01T00:00:00Z-{end}/*").parse().expect("a content range");
            let cut = ForwardedTemporalEntities {
                registration_id: None,
                mode: ForwardingMode::Inclusive,
                entities: Vec::new(),
                warnings: Vec::new(),
                linked_map: None,
                partial_pages: vec![PartialPage::Ranged(range), PartialPage::Unranged],
            };
            let stop = PageStop::of(&[cut], &params).expect("an answer cut short");
            assert_eq!(stop.past(&latest).is_some(), past, "{end} {params:?}");
        }
    }
}
