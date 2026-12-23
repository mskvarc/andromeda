//! Telling a source that pages on from one that repeats itself (clauses 5.5.9
//! and 6.3.10).
//!
//! A capture asks for the offset pages of a source until one says nothing lies
//! past it. A source that disregards `offset` answers the same page to every
//! one, and where that page is full or partial it always promises another. The
//! walk of a live query ends on the first page that brings nothing new, and so
//! does a pass: the source has failed to page, what it answered stands, and the
//! query's execution result names it (clause 6.3.17).
//!
//! Table 6.3.10-2 has a source asked past its end answer the last element of
//! its result set again. That is the end of its answer and no failure. Neither
//! are two pages in a row that hold no entity, once the pass met one: a source
//! that itself gathers partial answers marks every page partial, those past its
//! last entity too. The next pass asks it on, over the rest of the window. An
//! entity on a page past those two is then read from the cut onwards, since
//! nothing in the answers tells such a page from the end. A source that answers
//! a pass with empty partial pages alone promises what it never gives, and has
//! failed as one that repeats a page has.
//!
//! A registration is sent one read for each information block that covers the
//! query, so a page holds an entity once for each of its reads at most, and an
//! entity met less often than that may be new to one of them.

use andromeda_federation::{incomplete_answer::page_repeated, outcome::ForwardedTemporalEntities};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use std::collections::{HashMap, HashSet};

/// What every registration answered on the offset pages of one pass.
#[derive(Debug, Default)]
pub(super) struct AnsweredPages {
    /// The pages of each registration.
    of_registration: HashMap<Identifier, RegistrationPages>,
}

/// Whether the sources may hold another offset page, and which of them repeated
/// the one before.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PageReading {
    /// Whether another page is asked for.
    pub(super) continues: PassContinues,
    /// The registrations whose source answered a page it had answered.
    pub(super) repeating: Vec<Identifier>,
}

/// Whether a pass asks for another offset page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PassContinues {
    /// A source answered a full page, or a partial one, which may leave out
    /// entities of a full page whose every instance lies past its cut.
    Onward,
    /// No source holds more.
    Ended,
}

/// What the pages of one registration held.
#[derive(Debug, Default)]
struct RegistrationPages {
    /// The most reads any page answered.
    reads: usize,
    /// How often each entity was met.
    met: HashMap<Identifier, usize>,
    /// The entities a read's answer ended on.
    ended_on: HashSet<Identifier>,
    /// Whether the last page promised another and held no entity.
    empty: bool,
}

/// What one page of one registration says of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageStanding {
    /// It promises another page.
    Promising,
    /// It is the last one.
    Last,
    /// It promises another page and is one already answered.
    Repeated,
}

impl AnsweredPages {
    /// Read the next offset page, what every source answered to `page`, each
    /// asked for `page_size` entities. A source that repeats itself is given
    /// the warning that reports it.
    pub(super) fn read(&mut self, page: &mut [ForwardedTemporalEntities], page_size: u32) -> PageReading {
        let mut answers: HashMap<Identifier, Vec<&mut ForwardedTemporalEntities>> = HashMap::new();
        for answer in page {
            // clone: the answer keeps naming the registration it is gathered under
            if let Some(registration) = answer.registration_id.clone() {
                answers.entry(registration).or_default().push(answer);
            }
        }
        let mut reading = PageReading {
            continues: PassContinues::Ended,
            repeating: Vec::new(),
        };
        for (registration, mut answers) in answers {
            let pages = self.of_registration.entry(registration.clone()).or_default(); // clone: the pages outlive this reading of them
            match pages.read(&answers, page_size) {
                PageStanding::Promising => reading.continues = PassContinues::Onward,
                PageStanding::Last => {}
                PageStanding::Repeated => {
                    if let Some(answer) = answers.first_mut() {
                        answer.warnings.push(page_repeated(&registration));
                    }
                    reading.repeating.push(registration);
                }
            }
        }
        reading
    }
}

impl RegistrationPages {
    /// Read `answers`, the next page of the registration.
    fn read(&mut self, answers: &[&mut ForwardedTemporalEntities], page_size: u32) -> PageStanding {
        let promises_another = answers
            .iter()
            .any(|answer| answer.entities.len() >= page_size as usize || !answer.partial_pages.is_empty());
        self.reads = self.reads.max(answers.len());
        let past_the_end = answers
            .iter()
            .all(|answer| answer.entities.len() <= 1 && ids_of(answer).all(|entity_id| self.ended_on.contains(entity_id)));
        let mut empty = true;
        let mut brings_news = false;
        for entity_id in answers.iter().flat_map(|answer| ids_of(answer)) {
            empty = false;
            // clone: the entities outlive the page
            let times = self.met.entry(entity_id.clone()).or_default();
            brings_news |= *times < self.reads;
            *times += 1;
        }
        let empty_again = empty && self.empty;
        self.empty = empty && promises_another;
        self.ended_on.extend(answers.iter().filter_map(|answer| ids_of(answer).last().cloned())); // clone: the entities outlive the page
        match (promises_another, empty) {
            (false, _) => PageStanding::Last,
            (true, true) if empty_again && self.met.is_empty() => PageStanding::Repeated,
            (true, true) if empty_again => PageStanding::Last,
            (true, true) => PageStanding::Promising,
            (true, false) if brings_news => PageStanding::Promising,
            (true, false) if past_the_end => PageStanding::Last,
            (true, false) => PageStanding::Repeated,
        }
    }
}

/// The entities `answer` names, in its order.
fn ids_of(answer: &ForwardedTemporalEntities) -> impl DoubleEndedIterator<Item = &Identifier> {
    answer.entities.iter().filter_map(TemporalHistory::id)
}

#[cfg(test)]
mod tests {
    use crate::executor::answered_pages::{AnsweredPages, PageReading, PassContinues};
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage};
    use andromeda_http_headers::ngsild_content_range::NgsiLdContentRange;
    use andromeda_ngsi_ld_entity::document::EntityDocument;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{
        entity_system_times::EntitySystemTimes,
        registration::forwarding_mode::ForwardingMode,
        temporal::{temporal_document::TemporalDocument, temporal_history::TemporalHistory},
    };
    use indexmap::IndexMap;
    use pretty_assertions::assert_eq;

    /// The page size every source is asked for.
    const SIZE: u32 = 3;

    fn registration(name: &str) -> Identifier {
        format!("urn:ngsi-ld:ContextSourceRegistration:{name}").parse().expect("a valid identifier")
    }

    fn vehicle(number: u32) -> TemporalHistory {
        let document = EntityDocument::new(
            Some(format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")),
            vec!["https://example.com/Vehicle".parse().expect("a type")],
            None,
            None,
            IndexMap::new(),
        );
        TemporalHistory::Instances(TemporalDocument::new(document, EntitySystemTimes::default(), IndexMap::new()))
    }

    /// The whole answer of one read of the registration `name`.
    fn whole(name: &str, numbers: &[u32]) -> ForwardedTemporalEntities {
        ForwardedTemporalEntities {
            registration_id: Some(registration(name)),
            mode: ForwardingMode::Inclusive,
            entities: numbers.iter().copied().map(vehicle).collect(),
            warnings: Vec::new(),
            linked_map: None,
            partial_pages: Vec::new(),
        }
    }

    /// The same answer cut short (clause 6.3.10).
    fn partial(name: &str, numbers: &[u32]) -> ForwardedTemporalEntities {
        let range: NgsiLdContentRange = "DateTime 2024-01-01T00:00:00Z-2024-01-02T00:00:00Z/*".parse().expect("a content range");
        ForwardedTemporalEntities {
            partial_pages: vec![PartialPage::Ranged(range)],
            ..whole(name, numbers)
        }
    }

    /// What each of `pages` is read as, in turn: whether the pass goes on, and
    /// the registrations that repeated themselves.
    fn readings(pages: Vec<Vec<ForwardedTemporalEntities>>) -> Vec<(PassContinues, Vec<Identifier>)> {
        let mut answered = AnsweredPages::default();
        pages
            .into_iter()
            .map(|mut page| {
                let PageReading { continues, repeating } = answered.read(&mut page, SIZE);
                let warned: Vec<Identifier> = page
                    .iter()
                    .filter(|answer| !answer.warnings.is_empty())
                    .filter_map(|answer| answer.registration_id.clone())
                    .collect();
                assert_eq!(warned, repeating);
                (continues, repeating)
            })
            .collect()
    }

    /// Clause 5.5.9.1: a page may hold fewer entities than were asked for, and
    /// a partial one leaves out those it holds no instance of.
    #[test]
    fn a_full_or_partial_page_that_brings_an_entity_is_followed() {
        let on = (PassContinues::Onward, Vec::new());
        assert_eq!(
            readings(vec![
                vec![whole("b", &[1, 2, 3])],
                vec![partial("b", &[])],
                vec![partial("b", &[3, 4])],
                vec![whole("b", &[5])],
            ]),
            vec![on.clone(), on.clone(), on, (PassContinues::Ended, Vec::new())]
        );
    }

    #[test]
    fn a_page_answered_again_ends_the_pages_of_its_source() {
        let repeated = (PassContinues::Ended, vec![registration("b")]);
        for page in [&[1, 2][..], &[1, 2, 3], &[]] {
            assert_eq!(
                readings(vec![vec![partial("b", page)], vec![partial("b", page)]]),
                vec![(PassContinues::Onward, Vec::new()), repeated.clone()],
                "{page:?}"
            );
        }
        assert_eq!(
            readings(vec![vec![whole("b", &[1, 2, 3])], vec![whole("b", &[4, 5, 6])], vec![whole("b", &[1, 2, 3])]]).pop(),
            Some(repeated)
        );
    }

    /// Table 6.3.10-2: past its end a source answers "only the last element of
    /// the result set".
    #[test]
    fn the_last_entity_answered_past_the_end_is_the_end_of_the_answer() {
        let ended = Some((PassContinues::Ended, Vec::new()));
        assert_eq!(readings(vec![vec![partial("b", &[1, 2])], vec![partial("b", &[2])]]).pop(), ended);
        assert_eq!(readings(vec![vec![partial("b", &[1])], vec![partial("b", &[1])]]).pop(), ended);
    }

    /// A source that federates another marks every page partial while that one
    /// answers a part of the window, an empty page past its end as well.
    #[test]
    fn empty_partial_pages_past_an_entity_are_the_end_of_the_answer() {
        assert_eq!(
            readings(vec![vec![partial("b", &[1])], vec![partial("b", &[])], vec![partial("b", &[])]]),
            vec![
                (PassContinues::Onward, Vec::new()),
                (PassContinues::Onward, Vec::new()),
                (PassContinues::Ended, Vec::new())
            ]
        );
    }

    /// A source that answers its whole result whatever the offset promises no
    /// other page, so the pass another source keeps going reports nothing of it.
    #[test]
    fn a_whole_answer_is_no_repeated_page() {
        assert_eq!(
            readings(vec![
                vec![whole("b", &[1, 2]), whole("c", &[1, 2, 3])],
                vec![whole("b", &[1, 2]), whole("c", &[4])],
            ]),
            vec![(PassContinues::Onward, Vec::new()), (PassContinues::Ended, Vec::new())]
        );
    }

    /// Two information blocks of one registration are two reads, which meet an
    /// entity on pages of their own.
    #[test]
    fn an_entity_one_read_answered_may_be_new_to_the_other() {
        let on = (PassContinues::Onward, Vec::new());
        assert_eq!(
            readings(vec![
                vec![whole("b", &[4, 5, 6]), whole("b", &[1, 2, 3])],
                vec![whole("b", &[4, 5, 6])],
                vec![whole("b", &[4, 5, 6])],
            ]),
            vec![on.clone(), on, (PassContinues::Ended, vec![registration("b")])]
        );
    }
}
