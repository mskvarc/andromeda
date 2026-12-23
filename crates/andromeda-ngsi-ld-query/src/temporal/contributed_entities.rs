//! The entities a Context Source contributed a part of to a temporal query
//! under `splitEntities` (clause 5.7.4.4).

use crate::temporal::source_answers::SourceAnswers;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

/// How the local read renders a contributed entity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ContributedRendering {
    /// The local part is rendered like any other entity and merged with the
    /// parts the sources answered with.
    #[default]
    Local,
    /// The local part is rendered with every instance of the window, whatever
    /// `lastN` or page the query asks for. The merged instances are narrowed
    /// by `q` and the geo-query first, and `lastN` and the page count only the
    /// instances that remain (clause 5.7.4.4), so no part may stop short of
    /// the window on its own.
    WholeWindow,
    /// The local part is not rendered: the entity is rendered from its merged
    /// instances instead, which is what an aggregated temporal representation
    /// of an entity held in several parts needs (clause 5.7.4.4, "aggregated
    /// values of Attribute instances").
    Merged,
}

/// Where the value, geo and scope filters of an answered entity are decided.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum FilterDecision {
    /// By every holder over its own part, this broker included.
    #[default]
    ByEachHolder,
    /// Over the gathered parts, so the local read exempts the entity.
    AfterTheMerge,
}

/// The identifiers of every entity a Context Source answered a temporal query
/// with, and those among them the local read exempts from the filters.
///
/// Clause 5.7.4.4 applies the value, geo and scope filters of a split query to
/// an entity only after its parts from the sources and from this broker have
/// been aggregated. An entity no source answered with has no part outside this
/// broker in the queried interval, so its local part decides those filters
/// exactly; only the contributed entities are exempt from them locally. A query
/// whose filters every holder decides for itself contributes none, though a
/// source may have answered it, which [`ContributedEntities::answered`] says.
///
/// The identifiers are held sorted and without repetition, so membership is a
/// binary search and the order they are bound in is stable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContributedEntities {
    /// The answered identifiers, sorted by their text, each once.
    answered: Vec<Identifier>,
    /// Whether they are exempt from the filters.
    filters: FilterDecision,
    /// How the local read renders the exempt ones.
    rendering: ContributedRendering,
    /// What is said of the sources where none answered with an entity.
    unanswered: SourceAnswers,
}

impl ContributedEntities {
    /// The contributed entities `ids`, rendered as `rendering` says.
    pub fn new(ids: impl IntoIterator<Item = Identifier>, rendering: ContributedRendering) -> ContributedEntities {
        ContributedEntities {
            answered: in_text_order(ids),
            filters: FilterDecision::AfterTheMerge,
            rendering,
            unanswered: SourceAnswers::Absent,
        }
    }

    /// No contributed entity, of a query the sources answered with the entities
    /// `answered`.
    pub fn none_beside(answered: impl IntoIterator<Item = Identifier>) -> ContributedEntities {
        ContributedEntities {
            answered: in_text_order(answered),
            ..ContributedEntities::default()
        }
    }

    /// These entities, of a query that sources were asked, whether or not any
    /// answered.
    #[must_use]
    pub fn of_asked_sources(self) -> ContributedEntities {
        ContributedEntities {
            unanswered: SourceAnswers::Silent,
            ..self
        }
    }

    /// Whether any source answered the query.
    #[must_use]
    pub const fn source_answers(&self) -> SourceAnswers {
        if self.answered.is_empty() { self.unanswered } else { SourceAnswers::Held }
    }

    /// Every entity a source answered the query with, contributed or not,
    /// sorted by its text.
    #[must_use]
    pub fn answered(&self) -> &[Identifier] {
        &self.answered
    }

    /// Whether no source contributed any entity.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }

    /// Whether a source contributed a part of the entity `id`.
    #[must_use]
    pub fn contains(&self, id: &Identifier) -> bool {
        self.as_slice().binary_search_by(|held| held.as_str().cmp(id.as_str())).is_ok()
    }

    /// The contributed identifiers, sorted by their text.
    #[must_use]
    pub const fn as_slice(&self) -> &[Identifier] {
        match self.filters {
            FilterDecision::ByEachHolder => &[],
            FilterDecision::AfterTheMerge => self.answered.as_slice(),
        }
    }

    /// Whether the local read renders the entity `id`: every entity, except a
    /// contributed one rendered from its merged instances instead.
    #[must_use]
    pub fn renders_locally(&self, id: &Identifier) -> bool {
        match self.rendering {
            ContributedRendering::Local | ContributedRendering::WholeWindow => true,
            ContributedRendering::Merged => !self.contains(id),
        }
    }

    /// Whether the local read renders every instance of the window of the
    /// entity `id`, past any `lastN` or page, which it does for a contributed
    /// one whose merged instances are narrowed before they are bounded.
    #[must_use]
    pub fn reads_whole_window(&self, id: &Identifier) -> bool {
        match self.rendering {
            ContributedRendering::WholeWindow => self.contains(id),
            ContributedRendering::Local | ContributedRendering::Merged => false,
        }
    }
}

/// `ids` sorted by their text, each once.
fn in_text_order(ids: impl IntoIterator<Item = Identifier>) -> Vec<Identifier> {
    let mut ids: Vec<Identifier> = ids.into_iter().collect();
    ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use crate::temporal::{
        contributed_entities::{ContributedEntities, ContributedRendering},
        source_answers::SourceAnswers,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;

    fn id(raw: &str) -> Identifier {
        raw.parse().expect("valid identifier")
    }

    #[test]
    fn an_empty_set_contains_nothing() {
        let contributed = ContributedEntities::default();
        assert!(contributed.is_empty());
        assert!(!contributed.contains(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(contributed.renders_locally(&id("urn:ngsi-ld:Vehicle:1")));
    }

    #[test]
    fn a_query_naming_no_contribution_still_says_whether_a_source_answered() {
        pretty_assertions::assert_eq!(ContributedEntities::default().source_answers(), SourceAnswers::Absent);
        let answered = ContributedEntities::none_beside([id("urn:ngsi-ld:Vehicle:2"), id("urn:ngsi-ld:Vehicle:1")]);
        assert!(answered.is_empty());
        assert!(!answered.contains(&id("urn:ngsi-ld:Vehicle:1")));
        pretty_assertions::assert_eq!(answered.source_answers(), SourceAnswers::Held);
        pretty_assertions::assert_eq!(answered.answered(), &[id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")]);
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1")], ContributedRendering::Local);
        pretty_assertions::assert_eq!(contributed.source_answers(), SourceAnswers::Held);
        pretty_assertions::assert_eq!(contributed.answered(), contributed.as_slice());
    }

    #[test]
    fn a_locally_rendered_contribution_is_rendered_by_the_local_read() {
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1")], ContributedRendering::Local);
        assert!(contributed.renders_locally(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(!contributed.reads_whole_window(&id("urn:ngsi-ld:Vehicle:1")));
    }

    /// Clause 5.7.4.4 bounds the merged instances only once they are
    /// narrowed, so a contribution narrowed after the merge is read over the
    /// whole window, and every other entity as the query pages it.
    #[test]
    fn a_contribution_narrowed_after_the_merge_is_read_over_the_whole_window() {
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1")], ContributedRendering::WholeWindow);
        assert!(contributed.renders_locally(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(contributed.reads_whole_window(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(!contributed.reads_whole_window(&id("urn:ngsi-ld:Vehicle:2")));
    }

    #[test]
    fn membership_is_by_identifier() {
        let contributed = ContributedEntities::new(
            [id("urn:ngsi-ld:Vehicle:2"), id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")],
            ContributedRendering::Merged,
        );
        assert!(contributed.contains(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(contributed.contains(&id("urn:ngsi-ld:Vehicle:2")));
        assert!(!contributed.contains(&id("urn:ngsi-ld:Vehicle:3")));
        pretty_assertions::assert_eq!(contributed.as_slice(), &[id("urn:ngsi-ld:Vehicle:1"), id("urn:ngsi-ld:Vehicle:2")]);
        assert!(!contributed.renders_locally(&id("urn:ngsi-ld:Vehicle:1")));
        assert!(contributed.renders_locally(&id("urn:ngsi-ld:Vehicle:3")));
    }
}
