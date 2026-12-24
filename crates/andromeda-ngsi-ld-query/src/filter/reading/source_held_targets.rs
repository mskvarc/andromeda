//! The entities context sources hold that the rest of a Query Term holds for.
//!
//! Clause 4.5.23.1 makes two kinds of Relationship retrievable: one "targeting
//! a locally stored Entity" and one "annotated with an objectType whose object
//! is an Internal Linked Entity", which a context source may hold. A store
//! compiles a hop to a read of the entities it holds, so the entities of the
//! second kind are judged before it runs and the term is handed to it with the
//! ones that hold: it then holds, too, for an entity whose annotated
//! Relationship names one of them.

use crate::filter::reading::{
    filter_reading::FilterReading,
    term_reading::{TermReading, Test},
    terminal::Terminal,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use std::cmp::Ordering;

/// Entities a context source holds, each once, in the order of their
/// identifiers. There is always one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SourceHeldTargets(Vec<Identifier>);

impl SourceHeldTargets {
    /// The entities `ids` names, `None` when it names none.
    #[must_use]
    pub fn new(ids: impl IntoIterator<Item = Identifier>) -> Option<SourceHeldTargets> {
        let mut ids: Vec<Identifier> = ids.into_iter().collect();
        ids.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
        ids.dedup();
        (!ids.is_empty()).then_some(SourceHeldTargets(ids))
    }

    /// The identifiers, in order.
    #[must_use]
    pub const fn ids(&self) -> &[Identifier] {
        self.0.as_slice()
    }

    /// Whether `object`, an object of a Relationship, names one of them.
    #[must_use]
    pub fn names(&self, object: &str) -> bool {
        self.0.binary_search_by(|id| id.as_str().cmp(object)).is_ok()
    }
}

// Hand-written: an identifier has no order of its own, so the targets are
// ordered by its text, which no derive expresses.
impl Ord for SourceHeldTargets {
    fn cmp(&self, other: &SourceHeldTargets) -> Ordering {
        self.0.iter().map(Identifier::as_str).cmp(other.0.iter().map(Identifier::as_str))
    }
}

// Hand-written to agree with the order above.
impl PartialOrd for SourceHeldTargets {
    fn partial_cmp(&self, other: &SourceHeldTargets) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl TermReading {
    /// The Relationships the term crosses to reach the entity its hop at
    /// `depth`, counted from zero, lands on, outermost first.
    #[must_use]
    pub fn crossed(&self, depth: usize) -> Vec<&AttributeIri> {
        self.hops.iter().take(depth + 1).map(|hop| &hop.relationship).collect()
    }

    /// What the term asks of the entity its hop at `depth`, counted from
    /// zero, lands on: the term with that hop and every one before it crossed.
    #[must_use]
    pub fn beyond(&self, depth: usize) -> TermReading {
        TermReading {
            hops: self.hops.iter().skip(depth + 1).cloned().collect(),
            ..self.clone()
        }
    }

    /// The term asking, in place of its hop at `depth` and all beyond it,
    /// that the annotated Relationship the hop crosses names one of
    /// `targets`; `None` when the term has no hop there.
    fn naming(&self, depth: usize, targets: SourceHeldTargets) -> Option<TermReading> {
        let hop = self.hops.get(depth)?;
        Some(TermReading {
            hops: self.hops.iter().take(depth).cloned().collect(),
            attribute: hop.relationship.clone(), // clone: the term keeps the hop it stands beside
            sub_attributes: Vec::new(),
            terminal: Terminal::OwnValue,
            test: Test::Names(targets),
        })
    }
}

impl FilterReading {
    /// This reading, each term crossing a Relationship also holding where one
    /// of its hops names an entity a context source holds and the rest of the
    /// term holds for. `held` gives those entities for a term and the depth of
    /// a hop, counted from zero.
    ///
    /// Every term is existential over the entities its hops reach (clause 4.9
    /// EXAMPLE 13), so it holds when it does over the entities the store holds
    /// or over the others, and the two are a disjunction.
    #[must_use]
    pub fn reaching(&self, held: &impl Fn(&TermReading, usize) -> Option<SourceHeldTargets>) -> FilterReading {
        self.with_alternatives(held).normal_form()
    }

    /// The reading of [`FilterReading::reaching`] before its normal form.
    fn with_alternatives(&self, held: &impl Fn(&TermReading, usize) -> Option<SourceHeldTargets>) -> FilterReading {
        match self {
            FilterReading::All(children) => FilterReading::All(children.iter().map(|child| child.with_alternatives(held)).collect()),
            FilterReading::Any(children) => FilterReading::Any(children.iter().map(|child| child.with_alternatives(held)).collect()),
            FilterReading::Term(term) => {
                let named = (0..term.hops.len()).filter_map(|depth| term.naming(depth, held(term, depth)?));
                let mut either = vec![FilterReading::Term(term.clone())];
                either.extend(named.map(|naming| FilterReading::Term(Box::new(naming))));
                FilterReading::Any(either)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        filter::{
            Filter,
            language_matching::LanguageMatching,
            reading::{filter_reading::FilterReading, hop::Hop, source_held_targets::SourceHeldTargets, term_reading::Test},
        },
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
    };
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;

    fn reading(q: &str) -> FilterReading {
        let filter = EXAMPLE_NAMESPACE
            .expanded(q.parse::<Filter<Written>>().expect("a clause 4.9 filter"))
            .expect("the names expand");
        FilterReading::of(&filter, LanguageMatching::TagEquality)
    }

    fn id(name: &str) -> Identifier {
        format!("urn:ngsi-ld:Room:{name}").parse().expect("an identifier")
    }

    /// The Relationships and the entities of every alternative `reached` adds.
    fn named(reached: &FilterReading) -> Vec<(Vec<String>, Vec<String>)> {
        reached
            .terms()
            .into_iter()
            .filter_map(|term| match term.test() {
                Test::Names(targets) => Some((
                    term.hops()
                        .iter()
                        .map(Hop::relationship)
                        .chain([term.attribute()])
                        .map(ToString::to_string)
                        .collect(),
                    targets.ids().iter().map(ToString::to_string).collect(),
                )),
                Test::Exists | Test::Value(_) => None,
            })
            .collect()
    }

    /// Clause 4.5.23.1: a hop reaches an entity a context source holds as well
    /// as one the store holds, at every depth of the term.
    #[test]
    fn each_hop_also_names_the_entities_a_source_holds() {
        let filter = reading("height==1;room{building{name}}==\"x\"");
        let reached = filter.reaching(&|term, depth| {
            (!term.hops().is_empty())
                .then(|| SourceHeldTargets::new([id(&format!("at-{depth}"))]))
                .flatten()
        });
        pretty_assertions::assert_eq!(
            named(&reached),
            vec![
                (vec!["https://example.com/room".to_owned()], vec!["urn:ngsi-ld:Room:at-0".to_owned()]),
                (
                    vec!["https://example.com/room".to_owned(), "https://example.com/building".to_owned()],
                    vec!["urn:ngsi-ld:Room:at-1".to_owned()]
                ),
            ]
        );
        pretty_assertions::assert_eq!(reached.terms().len(), filter.terms().len() + 2);
    }

    /// A filter whose hops reach nothing outside the store is the filter as it
    /// was, so the store runs the statement it runs without a context source.
    #[test]
    fn a_filter_reaching_no_source_is_left_as_it_is() {
        let filter = reading("height==1;room{temperature}>30|room");
        pretty_assertions::assert_eq!(filter.reaching(&|_, _| None), filter);
    }

    /// What is left of a term past a hop is what the entity the hop lands on
    /// is asked.
    #[test]
    fn a_term_past_its_hop_is_asked_of_the_entity_it_lands_on() {
        let filter = reading("room{building{name}}==\"x\"");
        let terms = filter.terms();
        let term = terms.first().expect("one term");
        pretty_assertions::assert_eq!(FilterReading::Term(Box::new(term.beyond(0))), reading("building{name}==\"x\""));
        pretty_assertions::assert_eq!(FilterReading::Term(Box::new(term.beyond(1))), reading("name==\"x\""));
        pretty_assertions::assert_eq!(term.crossed(1).len(), 2);
    }

    #[test]
    fn the_targets_are_found_by_their_text_and_kept_once() {
        let targets = SourceHeldTargets::new([id("b"), id("a"), id("b")]).expect("two entities");
        pretty_assertions::assert_eq!(targets.ids(), [id("a"), id("b")]);
        assert!(targets.names("urn:ngsi-ld:Room:b"));
        assert!(!targets.names("urn:ngsi-ld:Room:c"));
        assert!(SourceHeldTargets::new([]).is_none());
    }
}
