//! The entities context sources hold that the rest of a Query Term holds for.
//!
//! Clause 4.5.23.1 makes two kinds of Relationship retrievable: one "targeting
//! a locally stored Entity" and one "annotated with an objectType whose object
//! is an Internal Linked Entity", which a context source may hold. A store
//! compiles a hop to a read of the entities it holds, so the entities of the
//! second kind are judged before it runs and the term is handed to it with the
//! ones that hold: it then holds, too, for an entity whose annotated
//! Relationship names one of them.
//!
//! Under split Entities a context source may hold a further part of an entity
//! the store holds, and the store's own part decides nothing about the whole
//! (clause 4.3.6.7). Such an entity is judged by all its parts before the store
//! runs too, and the hop itself passes over it: a newer instance at a source
//! may make the term fail that holds for the part stored here.

use crate::filter::reading::{
    filter_reading::FilterReading,
    hop::Hop,
    term_reading::{TermReading, Test},
    terminal::Terminal,
};
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, identifier::Identifier};
use std::cmp::Ordering;

/// Entities a context source holds, or holds a part of, each once, in the order
/// of their identifiers. There is always one.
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

/// Who holds a linked entity, which decides the Relationships that reach it
/// (clause 4.5.23.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetHolders {
    /// Context sources alone: a Relationship annotated with an `objectType`
    /// reaches it.
    Sources,
    /// The store and context sources, a part each: it is stored here, so any
    /// Relationship naming it reaches it.
    StoreAndSources,
}

/// Entities a Relationship has to name one of, all held alike.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct NamedTargets {
    /// The entities.
    targets: SourceHeldTargets,
    /// Who holds them.
    holders: TargetHolders,
}

impl NamedTargets {
    /// `targets`, held by `holders`.
    #[must_use]
    pub const fn new(targets: SourceHeldTargets, holders: TargetHolders) -> NamedTargets {
        NamedTargets { targets, holders }
    }

    /// The entities.
    #[must_use]
    pub const fn targets(&self) -> &SourceHeldTargets {
        &self.targets
    }

    /// Who holds them.
    #[must_use]
    pub const fn holders(&self) -> TargetHolders {
        self.holders
    }
}

/// What judging the entities one hop lands on before the store runs came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JudgedTargets {
    /// Those the store holds a part of, whatever the verdict: the hop passes
    /// over them.
    pub assembled: Option<SourceHeldTargets>,
    /// Those the rest of the term holds for, one set for each way they are
    /// held.
    pub holding: Vec<NamedTargets>,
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

    /// The term, each hop passing over the entities `judged` has assembled for
    /// its depth.
    fn passing_over(&self, judged: &[JudgedTargets]) -> TermReading {
        let hops = self.hops.iter().zip(judged).map(|(hop, judged)| Hop {
            passed_over: judged.assembled.clone(), // clone: every term crossing the hop passes over the same entities
            ..hop.clone()
        });
        TermReading {
            hops: hops.collect(),
            ..self.clone()
        }
    }

    /// The term asking, in place of its hop at `depth` and all beyond it,
    /// that the Relationship the hop crosses names one of `targets`; `None`
    /// when the term has no hop there.
    fn naming(&self, depth: usize, targets: NamedTargets) -> Option<TermReading> {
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
    /// of its hops names an entity the rest of the term holds for, and each hop
    /// passing over the entities assembled from a stored part. `judged` gives
    /// both for a term and the depth of a hop, counted from zero.
    ///
    /// Every term is existential over the entities its hops reach (clause 4.9
    /// EXAMPLE 13), so it holds when it does over the entities the store judges
    /// or over the others, and the two are a disjunction.
    #[must_use]
    pub fn reaching(&self, judged: &impl Fn(&TermReading, usize) -> JudgedTargets) -> FilterReading {
        self.with_alternatives(judged).normal_form()
    }

    /// Whether a hop of one of its terms passes over entities assembled from their
    /// parts.
    #[must_use]
    pub fn passes_over_entities(&self) -> bool {
        self.terms().iter().any(|term| term.hops().iter().any(|hop| hop.passed_over().is_some()))
    }

    /// The reading of [`FilterReading::reaching`] before its normal form.
    fn with_alternatives(&self, judged: &impl Fn(&TermReading, usize) -> JudgedTargets) -> FilterReading {
        match self {
            FilterReading::All(children) => FilterReading::All(children.iter().map(|child| child.with_alternatives(judged)).collect()),
            FilterReading::Any(children) => FilterReading::Any(children.iter().map(|child| child.with_alternatives(judged)).collect()),
            FilterReading::Term(term) => {
                let judged: Vec<JudgedTargets> = (0..term.hops.len()).map(|depth| judged(term, depth)).collect();
                let own = term.passing_over(&judged);
                let holding = judged
                    .into_iter()
                    .enumerate()
                    .flat_map(|(depth, judged)| judged.holding.into_iter().map(move |targets| (depth, targets)));
                let named: Vec<FilterReading> = holding
                    .filter_map(|(depth, targets)| own.naming(depth, targets))
                    .map(|naming| FilterReading::Term(Box::new(naming)))
                    .collect();
                let mut either = vec![FilterReading::Term(Box::new(own))];
                either.extend(named);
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
            reading::{
                filter_reading::FilterReading,
                hop::Hop,
                source_held_targets::{JudgedTargets, NamedTargets, SourceHeldTargets, TargetHolders},
                term_reading::Test,
            },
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

    fn targets(names: &[&str]) -> Option<SourceHeldTargets> {
        SourceHeldTargets::new(names.iter().map(|name| id(name)))
    }

    /// The Room `name` holding the rest of a term, held by `holders`.
    fn holding(name: &str, holders: TargetHolders) -> Vec<NamedTargets> {
        targets(&[name]).map(|targets| NamedTargets::new(targets, holders)).into_iter().collect()
    }

    /// The Relationships and the entities of every alternative `reached` adds.
    fn named(reached: &FilterReading) -> Vec<(Vec<String>, Vec<String>)> {
        reached
            .terms()
            .into_iter()
            .filter_map(|term| match term.test() {
                Test::Names(named) => Some((
                    term.hops()
                        .iter()
                        .map(Hop::relationship)
                        .chain([term.attribute()])
                        .map(ToString::to_string)
                        .collect(),
                    named.targets().ids().iter().map(ToString::to_string).collect(),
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
        let reached = filter.reaching(&|_, depth| JudgedTargets {
            holding: holding(&format!("at-{depth}"), TargetHolders::Sources),
            ..JudgedTargets::default()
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
        pretty_assertions::assert_eq!(filter.reaching(&|_, _| JudgedTargets::default()), filter);
    }

    /// Clause 4.3.6.7: an entity assembled from its parts was judged by all of
    /// them, so no term crosses into the part stored here, the ones past a
    /// further hop included, whether or not the whole held.
    #[test]
    fn every_term_passes_over_the_entities_assembled_at_the_hops_it_crosses() {
        let filter = reading("room{building{name}}==\"x\"");
        let reached = filter.reaching(&|_, depth| match depth {
            0 => JudgedTargets {
                assembled: targets(&["cold", "warm"]),
                holding: holding("warm", TargetHolders::StoreAndSources),
            },
            _ => JudgedTargets {
                holding: holding("far", TargetHolders::Sources),
                ..JudgedTargets::default()
            },
        });
        let passed_over: Vec<Vec<Option<&SourceHeldTargets>>> = reached.terms().iter().map(|term| term.hops().iter().map(Hop::passed_over).collect()).collect();
        let rooms = targets(&["cold", "warm"]);
        pretty_assertions::assert_eq!(
            passed_over,
            vec![vec![], vec![rooms.as_ref()], vec![rooms.as_ref(), None]],
            "the Rooms that hold, the Buildings that do and the term itself"
        );
    }

    /// An entity is found by the reading of a filter as it was written, so what
    /// a hop passes over is no part of it.
    #[test]
    fn a_hop_passing_over_nothing_is_serialised_without_the_member() {
        let written = sonic_rs::to_string(&reading("room{building{name}}==\"x\"")).expect("JSON");
        assert!(!written.contains("passed_over"), "{written}");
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
