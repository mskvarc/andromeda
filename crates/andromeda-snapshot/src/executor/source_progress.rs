//! Whether the answers of a source to the passes of a capture lead on (clauses
//! 5.16.1.4, 6.3.10 and 6.3.17).
//!
//! A source leads no further where a resumed pass finds that it disregards the
//! window, answering instances from before the instant the pass resumed at and none
//! the capture lacks, or that its cut is no further than that instant, or that it
//! moves its cut on and on without such an instance. The last is what a source does
//! that reads a stretch of time for each answer of a window without an end, and
//! [`FRUITLESS_PARTS`] in a row are the most it is asked for.
//!
//! Every pass goes on from the cut of one of the sources. It brings an instance of
//! that source the capture lacks, or it counts against the source, so the passes end
//! once the sources hold no more.

use andromeda_federation::incomplete_answer::{FRUITLESS_PARTS, history_cut_short, history_without_end, page_repeated};
use andromeda_http_headers::ngsild_warning::NgsiLdWarning;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, time_prop::TimeProp};
use andromeda_ngsi_ld_model::temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory};
use andromeda_ngsi_ld_query::temporal::instance_page::PageDirection;
use chrono::{DateTime, Utc};
use std::mem;

/// What a source makes of the window of a resumed pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowReading {
    /// It answers what stands in it.
    Honoured,
    /// It answers what stands before it too.
    Disregarded,
}

/// The pass over the rest of the window from an instant on.
#[derive(Debug, Clone, Copy)]
pub(super) struct ResumedPass {
    /// The instant it resumed at.
    pub(super) at: DateTime<Utc>,
    /// The direction the passes run in.
    pub(super) direction: PageDirection,
}

impl ResumedPass {
    /// Whether an instance of `entities`, which a source answered to the pass, stands
    /// on `timeproperty` before the instant it resumed at, outside its window.
    pub(super) fn is_disregarded_by(self, entities: &[TemporalHistory], timeproperty: TimeProp) -> bool {
        let mut instances = entities
            .iter()
            .filter_map(TemporalHistory::instances)
            .flat_map(TemporalDocument::axis_instances);
        instances.any(|(_, instance)| {
            let instant = instance.instant_on(timeproperty);
            instant.is_some_and(|instant| instant != self.at && self.direction.holds(self.at, instant))
        })
    }
}

/// How far the answers of one source led.
#[derive(Debug, Default)]
pub(super) struct SourceProgress {
    /// The cut of the last pass, `None` where its answer was complete.
    cut: Option<DateTime<Utc>>,
    /// How many instances the current pass answered that no earlier one did.
    fresh: usize,
    /// How many passes in a row went on from its cut and answered none.
    fruitless: u32,
}

impl SourceProgress {
    /// Take in `document`, what the current pass answered of an entity that no earlier
    /// one did.
    pub(super) fn bring(&mut self, document: &TemporalDocument) {
        self.fresh += document.axis_instances().count();
    }

    /// End the current pass, which was cut at `cut` for this source, the one of
    /// `registration`: `resumed` where it isn't the first, and `window` what the
    /// source makes of it then.
    ///
    /// Returns the warning that reports that the source leads no further, `None` while
    /// it does or its answer is complete.
    pub(super) fn end_of(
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
