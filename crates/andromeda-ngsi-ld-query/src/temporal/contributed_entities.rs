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

/// The identifiers of every entity a Context Source answered a split temporal
/// query with.
///
/// Clause 5.7.4.4 applies the value, geo and scope filters to an entity only
/// after its parts from the sources and from this broker have been
/// aggregated. An entity no source answered with has no part outside this
/// broker in the queried interval, so its local part decides those filters
/// exactly; only the entities named here are exempt from them locally. A query
/// whose filters every holder decides for itself names none, though a source
/// may have answered it, which [`ContributedEntities::source_answers`] says.
///
/// The identifiers are held sorted and without repetition, so membership is a
/// binary search and the order they are bound in is stable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContributedEntities {
    /// The contributed identifiers, sorted by their text, each once.
    ids: Vec<Identifier>,
    /// How the local read renders them.
    rendering: ContributedRendering,
    /// Whether any source answered the query, with one of them or another.
    source_answers: SourceAnswers,
}

impl ContributedEntities {
    /// The contributed entities `ids`, rendered as `rendering` says.
    pub fn new(ids: impl IntoIterator<Item = Identifier>, rendering: ContributedRendering) -> ContributedEntities {
        let mut ids: Vec<Identifier> = ids.into_iter().collect();
        ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        ids.dedup();
        let source_answers = if ids.is_empty() { SourceAnswers::Absent } else { SourceAnswers::Held };
        ContributedEntities {
            ids,
            rendering,
            source_answers,
        }
    }

    /// No contributed entity, of a query the sources answered as
    /// `source_answers` says.
    #[must_use]
    pub fn none_beside(source_answers: SourceAnswers) -> ContributedEntities {
        ContributedEntities {
            source_answers,
            ..ContributedEntities::default()
        }
    }

    /// Whether any source answered the query.
    #[must_use]
    pub const fn source_answers(&self) -> SourceAnswers {
        self.source_answers
    }

    /// Whether no source contributed any entity.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Whether a source contributed a part of the entity `id`.
    #[must_use]
    pub fn contains(&self, id: &Identifier) -> bool {
        self.ids.binary_search_by(|held| held.as_str().cmp(id.as_str())).is_ok()
    }

    /// The contributed identifiers, sorted by their text.
    #[must_use]
    pub fn as_slice(&self) -> &[Identifier] {
        &self.ids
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
        let answered = ContributedEntities::none_beside(SourceAnswers::Held);
        assert!(answered.is_empty());
        pretty_assertions::assert_eq!(answered.source_answers(), SourceAnswers::Held);
        let contributed = ContributedEntities::new([id("urn:ngsi-ld:Vehicle:1")], ContributedRendering::Local);
        pretty_assertions::assert_eq!(contributed.source_answers(), SourceAnswers::Held);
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
