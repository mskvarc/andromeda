//! Whether the answers of a source to the passes over a history lead on (clauses
//! 5.7.4.4, 5.16.1.4, 6.3.10 and 6.3.17).
//!
//! A read of the whole history of a window, for an answer or for a Snapshot, asks a
//! source that stops short again, each time for the rest of the window. The source
//! leads no further where such a pass finds that it disregards the window, answering
//! instances from before the instant the pass resumed at and none that are new, or
//! that its cut is no further than that instant, or that it moves its cut on and on
//! without such an instance. The last is what a source does that reads a stretch of
//! time for each answer of a window without an end, and [`FRUITLESS_PARTS`] in a row
//! are the most it is asked for.
//!
//! Every pass goes on from the cut of one of the sources. It brings a new instance of
//! that source, or it counts against the source, so the passes end once the sources
//! hold no more. The Scope history is no part of either: the Scope in force is answered
//! again in every pass.

use crate::incomplete_answer::{FRUITLESS_PARTS, history_cut_short, history_without_end, page_repeated};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use chrono::{DateTime, Utc};
use std::mem;

/// What a source makes of the window of a resumed pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowReading {
    /// It answers what stands in it.
    Honoured,
    /// It answers what stands before it too.
    Disregarded,
}

/// The pass over the rest of the window from an instant on.
#[derive(Debug, Clone, Copy)]
pub struct ResumedPass {
    /// The instant it resumed at.
    pub at: DateTime<Utc>,
    /// The direction the passes run in.
    pub direction: PageDirection,
}

impl ResumedPass {
    /// What a source makes of the window that answers the pass with instances at
    /// `instants`: one before the instant it resumed at stands outside of it.
    #[must_use]
    pub fn window_reading(self, instants: impl IntoIterator<Item = DateTime<Utc>>) -> WindowReading {
        if instants.into_iter().any(|instant| instant != self.at && self.direction.holds(self.at, instant)) {
            WindowReading::Disregarded
        } else {
            WindowReading::Honoured
        }
    }

    /// Whether an instance at `instant` is one the passes before had no answer for.
    #[must_use]
    pub fn reads_on_to(self, instant: DateTime<Utc>) -> bool {
        !self.direction.holds(self.at, instant)
    }
}

/// How far the answers of one source led.
#[derive(Debug, Default)]
pub struct SourceProgress {
    /// The cut of the last pass, `None` where its answer was complete.
    cut: Option<DateTime<Utc>>,
    /// How many instances the current pass answered that no earlier one did.
    fresh: usize,
    /// How many passes in a row went on from its cut and answered none.
    fruitless: u32,
}

impl SourceProgress {
    /// Whether the last pass was cut short for the source.
    #[must_use]
    pub const fn is_cut_short(&self) -> bool {
        self.cut.is_some()
    }

    /// Take in that the current pass answered `instances` that no earlier one did.
    pub const fn bring(&mut self, instances: usize) {
        self.fresh += instances;
    }

    /// End the current pass, which was cut at `cut` for this source, the one of
    /// `registration`: `resumed` where it isn't the first, and `window` what the
    /// source makes of it then.
    ///
    /// Returns the warning that reports that the source leads no further, `None` while
    /// it does or its answer is complete.
    #[must_use]
    pub fn end_of(
        &mut self,
        registration: &Identifier,
        resumed: Option<ResumedPass>,
        cut: Option<DateTime<Utc>>,
        window: WindowReading,
    ) -> Option<NgsiLdWarning> {
        let before = mem::replace(&mut self.cut, cut);
        let fresh = mem::take(&mut self.fresh);
        let (ResumedPass { at, direction }, cut) = resumed.zip(cut)?;
        if window == WindowReading::Disregarded && fresh == 0 {
            return Some(page_repeated(registration));
        }
        if direction.holds(at, cut) {
            return Some(history_cut_short(registration));
        }
        if fresh > 0 {
            self.fruitless = 0;
        } else if before.is_some_and(|before| direction.holds(at, before)) {
            // A pass that goes on from the cut of another source asks this one again for what it answered.
            self.fruitless += 1;
        }
        (self.fruitless >= FRUITLESS_PARTS).then(|| history_without_end(registration))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        incomplete_answer::{FRUITLESS_PARTS, history_cut_short, history_without_end, page_repeated},
        source_progress::{ResumedPass, SourceProgress, WindowReading},
    };
    use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
    use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time::date_time::NgsiLdDateTime};
    use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
    use chrono::{DateTime, TimeDelta, Utc};
    use std::num::NonZeroU32;

    fn start() -> DateTime<Utc> {
        "2026-11-06T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get()
    }

    fn registration() -> Identifier {
        "urn:ngsi-ld:ContextSourceRegistration:1".parse().expect("a valid identifier")
    }

    /// After how many passes a source ends that answers each with `instants`, hours past
    /// the start, and a cut at `cut` of the pass, and what is reported of it.
    fn ends(instants: &[i64], cut: impl Fn(i64) -> i64) -> (i64, NgsiLdWarning) {
        let hour = |hour: i64| start() + TimeDelta::hours(hour);
        let mut progress = SourceProgress::default();
        let mut resumed = None;
        let end = (0..1_000).find_map(|pass| {
            let window = resumed.map_or(WindowReading::Honoured, |resumed: ResumedPass| {
                progress.bring(instants.iter().filter(|instant| resumed.reads_on_to(hour(**instant))).count());
                resumed.window_reading(instants.iter().map(|instant| hour(*instant)))
            });
            let warning = progress.end_of(&registration(), resumed, Some(hour(cut(pass))), window);
            resumed = Some(ResumedPass {
                at: hour(cut(pass)),
                direction: PageDirection::Forward,
            });
            warning.map(|warning| (pass, warning))
        });
        end.expect("the passes end")
    }

    #[test]
    fn a_source_that_answers_nothing_new_ends() {
        let source = registration();
        pretty_assertions::assert_eq!(ends(&[1], |pass| 2 + pass), (1, page_repeated(&source)));
        pretty_assertions::assert_eq!(ends(&[1], |_| 2), (1, page_repeated(&source)));
        pretty_assertions::assert_eq!(ends(&[], |_| 2), (1, history_cut_short(&source)));
        pretty_assertions::assert_eq!(ends(&[], |pass| pass), (i64::from(FRUITLESS_PARTS), history_without_end(&source)));
    }

    /// A window that is disregarded may still bring what the passes before had no answer
    /// for, so the source is read on until it brings nothing.
    #[test]
    fn a_source_that_disregards_the_window_is_read_while_it_answers_new_instances() {
        pretty_assertions::assert_eq!(ends(&[1, 3, 5], |pass| 2 * (pass + 1)), (3, page_repeated(&registration())));
    }

    #[test]
    fn an_instance_at_the_instant_two_passes_meet_stands_in_both() {
        for direction in [PageDirection::Forward, PageDirection::Backward { requested: NonZeroU32::MIN }] {
            let pass = ResumedPass { at: start(), direction };
            pretty_assertions::assert_eq!(pass.window_reading([start()]), WindowReading::Honoured);
            assert!(!pass.reads_on_to(start()));
        }
    }
}
