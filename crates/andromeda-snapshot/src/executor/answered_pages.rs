//! Telling a source that pages on from one that repeats itself (clauses 5.5.9
//! and 6.3.10).
//!
//! Clause 5.5.9.1 has a source say with each page whether another follows, by a
//! `Link` with the relation `next`. A capture asks a source that names one for it,
//! whatever the page it came with holds: a partial page leaves out every entity
//! without an instance before its cut, so however many empty ones follow each
//! other an entity can lie past them. The answer ends with the first page that
//! names none.
//!
//! A source that has named no page is asked for the next offset for as long as
//! its pages are full or partial. Two partial ones in a row that hold no entity
//! are its end: a source that itself gathers partial answers marks every page
//! partial, those past its last entity too. The next pass asks it on, over the rest
//! of the window. An entity on a page past those two is then read from the cut
//! onwards, since nothing in the answers tells such a page from the end.
//!
//! Clause 5.5.9.2 leaves it to a source whether it reads `offset`. One that
//! doesn't answers its one page again, as one asked past its end answers "only the
//! last element of the result set" again (Table 6.3.10-2). Neither named a page it
//! failed to give, so either has reached the end of its answer. The first may
//! disregard the window as well, which the next pass shows by what it answers.
//!
//! A source that names a next page and answers one it had answered has failed to
//! page: what it answered stands, and the query's execution result names it
//! (clause 6.3.17). So has one whose empty pages name a next one for as many
//! entities as the query may gather.
//!
//! A registration can be sent several reads, for the information blocks that cover
//! the query and the identifiers each narrows its types to, so a page holds an
//! entity once for each of its reads at most, and an entity met less often than
//! that may be new to one of them.

use andromeda_federation::{incomplete_answer::page_repeated, outcome::ForwardedTemporalEntities, result_budget::ResultLimits};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use std::collections::HashMap;

/// What every registration answered on the pages of one pass.
#[derive(Debug)]
pub(super) struct AnsweredPages {
    /// The pages of each registration.
    of_registration: HashMap<Identifier, RegistrationPages>,
    /// How many entities each source is asked for on a page.
    page_size: u32,
    /// The limits the pass is charged under.
    limits: ResultLimits,
}

/// Which sources may hold another page, and which of them repeated the one
/// before.
#[derive(Debug, PartialEq, Eq, Default)]
pub(super) struct PageReading {
    /// The registrations whose source is asked for another page. A pass ends
    /// where there is none.
    pub(super) promising: Vec<Identifier>,
    /// The registrations whose source answered a page it had answered in the place
    /// of the one it had named.
    pub(super) repeating: Vec<Identifier>,
}

/// What the pages of one registration held.
#[derive(Debug, Default)]
struct RegistrationPages {
    /// The most reads any page answered.
    reads: usize,
    /// How often each entity was met.
    met: HashMap<Identifier, usize>,
    /// Whether a page named the next one, so that the last one names none.
    linked: bool,
    /// How many pages in a row, the last one among them, promised another and held
    /// no entity.
    empty: u32,
}

/// What one page of one registration says of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageStanding {
    /// It promises another page.
    Promising,
    /// It is the last one.
    Last,
    /// It stands for the one its source had named and is one already answered.
    Repeated,
}

impl AnsweredPages {
    /// The pages of a pass that asks each source for `page_size` entities at a
    /// time and is held to `limits`.
    pub(super) fn of_size(page_size: u32, limits: ResultLimits) -> AnsweredPages {
        AnsweredPages {
            of_registration: HashMap::new(),
            page_size,
            limits,
        }
    }

    /// Read the next page, what every source answered to `page`, each naming the
    /// one after it where `names_next` says so. A source that repeats itself is
    /// given the warning that reports it.
    pub(super) fn read(&mut self, page: &mut [ForwardedTemporalEntities], names_next: impl Fn(&Identifier) -> bool) -> PageReading {
        let mut answers: HashMap<Identifier, Vec<&mut ForwardedTemporalEntities>> = HashMap::new();
        for answer in page {
            // clone: the answer keeps naming the registration it is gathered under
            if let Some(registration) = answer.registration_id.clone() {
                answers.entry(registration).or_default().push(answer);
            }
        }
        let mut reading = PageReading::default();
        for (registration, mut answers) in answers {
            let pages = self.of_registration.entry(registration.clone()).or_default(); // clone: the pages outlive this reading of them
            pages.linked |= names_next(&registration);
            let promises_another = if pages.linked {
                names_next(&registration)
            } else {
                answers
                    .iter()
                    .any(|answer| answer.entities.len() >= self.page_size as usize || !answer.partial_pages.is_empty())
            };
            match pages.read(&answers, promises_another, |empty| self.limits.are_spent_by(empty, self.page_size)) {
                PageStanding::Promising => reading.promising.push(registration),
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
    /// Read `answers`, the next page of the registration, which promises another
    /// where `promises_another` says so. Empty pages that name a next one end the
    /// answer once there are as many in a row as are `spent`.
    fn read(&mut self, answers: &[&mut ForwardedTemporalEntities], promises_another: bool, spent: impl Fn(u32) -> bool) -> PageStanding {
        self.reads = self.reads.max(answers.len());
        let mut empty = true;
        let mut brings_news = false;
        for entity_id in answers.iter().flat_map(|answer| ids_of(answer)) {
            empty = false;
            // clone: the entities outlive the page
            let times = self.met.entry(entity_id.clone()).or_default();
            brings_news |= *times < self.reads;
            *times += 1;
        }
        self.empty = if empty && promises_another { self.empty.saturating_add(1) } else { 0 };
        let ends_here = if self.linked { spent(self.empty) } else { self.empty > 1 };
        let leads_on = if empty { !ends_here } else { brings_news };
        match (promises_another, leads_on) {
            (true, true) => PageStanding::Promising,
            (true, false) if self.linked => PageStanding::Repeated,
            (true, false) | (false, _) => PageStanding::Last,
        }
    }
}

/// The entities `answer` names, in its order.
fn ids_of(answer: &ForwardedTemporalEntities) -> impl DoubleEndedIterator<Item = &Identifier> {
    answer.entities.iter().filter_map(TemporalHistory::id)
}

#[cfg(test)]
mod tests {
    use crate::executor::answered_pages::{AnsweredPages, PageReading};
    use andromeda_federation::{outcome::ForwardedTemporalEntities, partial_page::PartialPage, result_budget::ResultLimits};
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
    use std::num::NonZeroU32;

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

    /// Pages held to limits of twelve entities.
    fn answered() -> AnsweredPages {
        let limits = ResultLimits {
            distinct_entities: NonZeroU32::new(12).expect("a positive limit"),
            source_rows: NonZeroU32::MAX,
        };
        AnsweredPages::of_size(SIZE, limits)
    }

    /// The reading that goes on with the sources `promising` and names those
    /// `repeating`.
    fn reading(promising: &[&str], repeating: &[&str]) -> PageReading {
        let named = |names: &[&str]| names.iter().copied().map(registration).collect();
        PageReading {
            promising: named(promising),
            repeating: named(repeating),
        }
    }

    /// What `page` is read as after the pages `answered` holds, the sources
    /// `naming` each naming the one after it.
    fn read(answered: &mut AnsweredPages, mut page: Vec<ForwardedTemporalEntities>, naming: &[&str]) -> PageReading {
        let naming: Vec<Identifier> = naming.iter().copied().map(registration).collect();
        let mut reading = answered.read(&mut page, |registration| naming.contains(registration));
        let warned: Vec<Identifier> = page
            .iter()
            .filter(|answer| !answer.warnings.is_empty())
            .filter_map(|answer| answer.registration_id.clone())
            .collect();
        assert_eq!(warned, reading.repeating);
        reading.promising.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        reading
    }

    /// What each of `pages`, of sources that name no next one, is read as in turn.
    fn readings(pages: Vec<Vec<ForwardedTemporalEntities>>) -> Vec<PageReading> {
        let mut answered = answered();
        pages.into_iter().map(|page| read(&mut answered, page, &[])).collect()
    }

    /// Clause 5.5.9.1: a page may hold fewer entities than were asked for, and
    /// a partial one leaves out those it holds no instance of.
    #[test]
    fn a_full_or_partial_page_that_brings_an_entity_is_followed() {
        assert_eq!(
            readings(vec![
                vec![whole("b", &[1, 2, 3])],
                vec![partial("b", &[])],
                vec![partial("b", &[3, 4])],
                vec![whole("b", &[5])],
            ]),
            vec![reading(&["b"], &[]), reading(&["b"], &[]), reading(&["b"], &[]), reading(&[], &[])]
        );
    }

    /// Clause 5.5.9.2: a source that pages by its own pointers alone needn't read
    /// `offset`, and one that names no page has no other.
    #[test]
    fn a_page_answered_again_to_the_next_offset_is_the_end_of_the_answer_and_no_failure() {
        for page in [&[1, 2][..], &[1, 2, 3], &[]] {
            assert_eq!(
                readings(vec![vec![partial("b", page)], vec![partial("b", page)]]),
                vec![reading(&["b"], &[]), reading(&[], &[])],
                "{page:?}"
            );
        }
        assert_eq!(
            readings(vec![vec![whole("b", &[1, 2, 3])], vec![whole("b", &[4, 5, 6])], vec![whole("b", &[1, 2, 3])]]).pop(),
            Some(reading(&[], &[]))
        );
    }

    /// Table 6.3.10-2: past its end a source answers "only the last element of
    /// the result set".
    #[test]
    fn the_last_entity_answered_past_the_end_is_the_end_of_the_answer() {
        let ended = Some(reading(&[], &[]));
        assert_eq!(readings(vec![vec![partial("b", &[1, 2])], vec![partial("b", &[2])]]).pop(), ended);
        assert_eq!(readings(vec![vec![partial("b", &[1])], vec![partial("b", &[1])]]).pop(), ended);
    }

    /// Clause 5.5.9.1: a source that names a page after the one it answered isn't past
    /// its end, though it answers the last entity again.
    #[test]
    fn the_last_entity_answered_again_beside_a_next_page_is_a_failure_to_page() {
        for pages in [&[&[1][..], &[1]][..], &[&[1, 2], &[2]]] {
            let mut answered = answered();
            let read_as: Vec<PageReading> = pages.iter().map(|page| read(&mut answered, vec![whole("b", page)], &["b"])).collect();
            assert_eq!(read_as, [reading(&["b"], &[]), reading(&[], &["b"])], "{pages:?}");
        }
    }

    /// A source that federates another marks every page partial while that one
    /// answers a part of the window, an empty page past its end as well.
    #[test]
    fn empty_partial_pages_past_an_entity_are_the_end_of_the_answer() {
        assert_eq!(
            readings(vec![vec![partial("b", &[1])], vec![partial("b", &[])], vec![partial("b", &[])]]),
            vec![reading(&["b"], &[]), reading(&["b"], &[]), reading(&[], &[])]
        );
    }

    /// A source is asked for no more than it holds, however many pages another one
    /// has.
    #[test]
    fn a_source_that_ended_is_not_asked_on_with_another() {
        assert_eq!(
            readings(vec![
                vec![whole("b", &[1, 2]), whole("c", &[1, 2, 3]), partial("d", &[1])],
                vec![whole("c", &[4]), partial("d", &[2])],
            ]),
            vec![reading(&["c", "d"], &[]), reading(&["d"], &[])]
        );
    }

    /// Clause 5.5.9.1: the pointer says that a page follows, whatever the page it
    /// comes with holds, and the page without one is the last, full or partial.
    #[test]
    fn a_source_that_names_the_next_page_is_read_to_the_one_that_names_none() {
        let mut answered = answered();
        for page in [partial("b", &[1]), partial("b", &[]), partial("b", &[]), partial("b", &[]), whole("b", &[2])] {
            assert_eq!(read(&mut answered, vec![page], &["b"]), reading(&["b"], &[]));
        }
        assert_eq!(read(&mut answered, vec![partial("b", &[3, 4, 5])], &[]), reading(&[], &[]));
    }

    /// Four empty pages of three entities stand for the twelve the query may
    /// gather, whether or not the source answered one before them.
    #[test]
    fn a_source_that_names_empty_pages_for_ever_has_failed_to_page() {
        for first in [&[1][..], &[]] {
            let mut answered = answered();
            read(&mut answered, vec![partial("b", first)], &["b"]);
            let mut empty = 0;
            while read(&mut answered, vec![partial("b", &[])], &["b"]) == reading(&["b"], &[]) {
                empty += 1;
            }
            assert_eq!(empty, if first.is_empty() { 2 } else { 3 }, "{first:?}");
        }
        let mut answered = answered();
        read(&mut answered, vec![whole("b", &[1])], &["b"]);
        assert_eq!(read(&mut answered, vec![whole("b", &[1, 2])], &["b"]), reading(&["b"], &[]));
        assert_eq!(read(&mut answered, vec![whole("b", &[1, 2])], &["b"]), reading(&[], &["b"]));
    }

    /// Two information blocks of one registration are two reads, which meet an
    /// entity on pages of their own.
    #[test]
    fn an_entity_one_read_answered_may_be_new_to_the_other() {
        assert_eq!(
            readings(vec![
                vec![whole("b", &[4, 5, 6]), whole("b", &[1, 2, 3])],
                vec![whole("b", &[4, 5, 6])],
                vec![whole("b", &[4, 5, 6])],
            ]),
            vec![reading(&["b"], &[]), reading(&["b"], &[]), reading(&[], &[])]
        );
    }
}
