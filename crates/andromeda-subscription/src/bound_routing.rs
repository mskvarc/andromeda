//! The subscriptions whose `q` is one ordering of one attribute against a
//! number, routed by that number.
//!
//! A tenant may hold many subscriptions that differ only in the bound of one
//! comparison (`speed>1000`, `speed>1001`, and so on). Judged one by one, every
//! change costs a `q` evaluation for each of them, whichever passes. Such a
//! `q` asks whether a value of its target stands in its relation to the bound
//! (clause 4.9), so of the subscriptions sharing the target and the relation,
//! those one state passes are the ones whose bound lies on one side of a
//! point: the smaller bounds for `>` and `>=`, the larger for `<` and `<=`.
//! Each such group is held ordered by its bound, and the point is found by
//! bisection, each probe the `q` of the subscription at that place run on the
//! state: a group is judged in a logarithmic number of evaluations, by the
//! evaluator itself.
//!
//! The routing is a superset filter like every stage of the candidate index: a
//! subscription it keeps is still matched and filtered as any other, and one
//! it drops has a `q` no state of the change satisfies. A change with no state
//! to judge keeps every bounded subscription.

use crate::{compiled::CompiledSubscription, geo_routing::Placement};
use andromeda_context_commit::subscription_key::SubscriptionKey;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::{attribute_iri::AttributeIri, attribute_name::AttributeName};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_query::filter::reading::{
    filter_reading::FilterReading,
    operand::Operand,
    order_relation::OrderRelation,
    scalar_test::ScalarTest,
    term_reading::{TermReading, Test},
    terminal::Terminal,
    value_test::Polarity,
};
use andromeda_ngsi_ld_query_evaluation::queried_entity::linked_entities::NoLinkedEntities;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{collections::BTreeMap, sync::Arc};

/// What a bounded `q` compares its bound with, and how: its term without the
/// bound.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BoundedComparison {
    /// The attribute the term reads.
    attribute: AttributeIri,
    /// The sub-attributes it walks below the attribute.
    sub_attributes: Vec<AttributeName>,
    /// What the path ends on.
    terminal: Terminal,
    /// The relation the target stands in to the bound.
    relation: OrderRelation,
}

impl BoundedComparison {
    /// Whether a state passing a bound passes every smaller one, so the
    /// passing bounds of a group ordered by bound are a prefix of it rather
    /// than a suffix.
    const fn passes_smaller_bounds(&self) -> bool {
        match self.relation {
            OrderRelation::Greater | OrderRelation::GreaterOrEqual => true,
            OrderRelation::Less | OrderRelation::LessOrEqual => false,
        }
    }
}

/// One bounded subscription in its group.
#[derive(Debug)]
struct Bounded {
    /// Its bound.
    bound: JsonNumber,
    /// The subscription.
    key: SubscriptionKey,
}

/// The bounded subscriptions of one index, in groups by what they compare.
#[derive(Debug, Default)]
pub(crate) struct BoundRouting {
    /// Each group, ordered by bound.
    groups: BTreeMap<BoundedComparison, Vec<Bounded>>,
    /// The group each bounded subscription is filed in, and its bound.
    filed: FxHashMap<SubscriptionKey, (BoundedComparison, JsonNumber)>,
}

/// The comparison and the bound of `compiled`'s `q`, when the `q` is one
/// ordering of one attribute of the changed entity against a number.
pub(crate) fn bound_of(compiled: &CompiledSubscription) -> Option<(BoundedComparison, JsonNumber)> {
    let FilterReading::Term(term) = compiled.compiled_q.as_ref()?.compiled().reading() else {
        return None;
    };
    bounded_term(term)
}

/// The comparison and the bound of `term`, when it orders one attribute of the
/// changed entity against a number.
fn bounded_term(term: &TermReading) -> Option<(BoundedComparison, JsonNumber)> {
    let Test::Value(test) = term.test() else {
        return None;
    };
    if let (
        ScalarTest::Ordered {
            relation,
            operand: Operand::Number(bound),
        },
        Polarity::Asserted,
        [],
    ) = (test.test(), test.polarity(), term.hops())
    {
        Some((
            BoundedComparison {
                attribute: term.attribute().clone(),
                sub_attributes: term.sub_attributes().to_vec(),
                terminal: term.terminal().clone(),
                relation: *relation,
            },
            bound.clone(), // clone: the routing owns the bound it orders by, the compiled filter keeps its own
        ))
    } else {
        None
    }
}

impl BoundRouting {
    /// File the subscription `key` under `comparison` at `bound`.
    pub(crate) fn file(&mut self, key: SubscriptionKey, comparison: BoundedComparison, bound: JsonNumber) {
        let group = self.groups.entry(comparison.clone()).or_default(); // clone: the group map and the filing record each own the comparison
        let place = group.partition_point(|filed| filed.bound <= bound);
        group.insert(place, Bounded { bound: bound.clone(), key }); // clone: the group and the filing record each own the bound
        self.filed.insert(key, (comparison, bound));
    }

    /// Take the subscription `key` out of its group, if it is filed.
    pub(crate) fn unfile(&mut self, key: SubscriptionKey) {
        let Some((comparison, bound)) = self.filed.remove(&key) else {
            return;
        };
        if let Some(group) = self.groups.get_mut(&comparison) {
            let start = group.partition_point(|filed| filed.bound < bound);
            if let Some(offset) = group.get(start..).and_then(|equal| equal.iter().position(|filed| filed.key == key)) {
                group.remove(start + offset);
            }
            if group.is_empty() {
                self.groups.remove(&comparison);
            }
        }
    }

    /// Add to `routed` every bounded subscription whose `q` a state `placement`
    /// carries may pass, the `q` of each read from `entries`; every bounded
    /// subscription when it carries none.
    pub(crate) fn route(
        &self,
        placement: &Placement<'_, '_>,
        entries: &FxHashMap<SubscriptionKey, Arc<CompiledSubscription>>,
        routed: &mut FxHashSet<SubscriptionKey>,
    ) {
        let states: Vec<&EntityState> = match placement {
            Placement::Probed(readings) => (0..readings.len()).filter_map(|reading| readings.state(reading)).collect(),
            Placement::Unprobed => Vec::new(),
        };
        for (comparison, group) in &self.groups {
            let passing = if states.is_empty() {
                group.as_slice()
            } else {
                passing_in(comparison, group, &states, entries)
            };
            routed.extend(passing.iter().map(|filed| filed.key));
        }
    }
}

/// The part of `group` whose `q` one of `states` passes, found by bisection on
/// each state.
fn passing_in<'g>(
    comparison: &BoundedComparison,
    group: &'g [Bounded],
    states: &[&EntityState],
    entries: &FxHashMap<SubscriptionKey, Arc<CompiledSubscription>>,
) -> &'g [Bounded] {
    let holds = |filed: &Bounded, state: &EntityState| {
        entries
            .get(&filed.key)
            .and_then(|subscription| subscription.compiled_q.as_ref())
            .is_none_or(|query| query.prepared().holds(state, NoLinkedEntities))
    };
    if comparison.passes_smaller_bounds() {
        let end = states
            .iter()
            .map(|state| group.partition_point(|filed| holds(filed, state)))
            .max()
            .unwrap_or_default();
        group.get(..end).unwrap_or_default()
    } else {
        let start = states
            .iter()
            .map(|state| group.partition_point(|filed| !holds(filed, state)))
            .min()
            .unwrap_or(group.len());
        group.get(start..).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
