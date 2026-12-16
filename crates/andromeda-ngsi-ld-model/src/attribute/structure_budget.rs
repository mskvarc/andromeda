//! The structure of an entity recorded against the budget of values the entity
//! may still hold.
//!
//! An attribute, an instance and a sub-attribute each cost the entity values
//! when it is counted (ETSI GS CIM 009 v1.9.1 clause 6.3.2), and each costs
//! the broker far more than the text that wrote it. A body of millions of them
//! is therefore read against the budget too, each element charged the values
//! the count is certain to make of it: once the budget is spent the entity is
//! certain to be over its limit, and the rest of that structure is skipped
//! instead of recorded. A node read without a budget records everything.

use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    value_budget::{BudgetMark, Spent, ValueBudget},
};

/// An element of an entity's structure the reading records, by the values
/// the count of the entity is certain to make of it alone, apart from the
/// elements below it, which are recorded on their own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Recorded {
    /// An attribute or sub-attribute member, counted as one value whatever
    /// it holds: the NGSI-LD Null in its place is one.
    Member,
    /// An instance counted for itself alone.
    Instance,
    /// An instance of the entity model, counted as itself and the family the
    /// expansion always writes for it.
    TypedInstance,
}

impl Recorded {
    /// The values the count is certain to make of the element.
    const fn values(self) -> usize {
        match self {
            Recorded::Member | Recorded::Instance => 1,
            Recorded::TypedInstance => 2,
        }
    }
}

/// Whether the entity `node` belongs to has no attribute, instance or
/// sub-attribute left to record.
pub(crate) fn is_spent<'n, N: CompactNode<'n>>(node: N) -> bool {
    node.value_budget().is_some_and(ValueBudget::is_structure_spent)
}

/// How many elements recorded as `recorded` the entity `node` belongs to may
/// still record, when it is held to a limit.
pub(crate) fn room<'n, N: CompactNode<'n>>(node: N, recorded: Recorded) -> Option<usize> {
    node.value_budget().map(|budget| budget.structure_left().div_ceil(recorded.values()))
}

/// Record one element of the entity `node` belongs to.
pub(crate) fn spend<'n, N: CompactNode<'n>>(node: N, recorded: Recorded) {
    if let Some(budget) = node.value_budget() {
        budget.spend_structure(recorded.values());
    }
}

/// Note what the entity `node` belongs to may still record, when it is held to
/// a limit.
pub(crate) fn mark<'n, N: CompactNode<'n>>(node: N) -> Option<BudgetMark> {
    node.value_budget().map(ValueBudget::mark)
}

/// What was recorded since `mark`, net of refunds.
pub(crate) fn spent_since<'n, N: CompactNode<'n>>(node: N, mark: Option<BudgetMark>) -> Spent {
    match (node.value_budget(), mark) {
        (Some(budget), Some(mark)) => budget.spent_since(mark),
        (Some(_) | None, None) | (None, Some(_)) => Spent::default(),
    }
}

/// Give back what a member recorded that a later one of the same name
/// replaced.
pub(crate) fn refund<'n, N: CompactNode<'n>>(node: N, spent: Spent) {
    if let Some(budget) = node.value_budget() {
        budget.refund_spent(spent);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        attribute::{
            instance::{Attribute, AttributeValue},
            structure_budget::{Recorded, is_spent, mark, refund, room, spend, spent_since},
        },
        bounded_read_failure::BoundedReadFailure,
        entity::Entity,
        request_body::{DecodeBounds, RequestBody, read_within_bounds},
        request_node::NodeRead,
    };
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_geometry::geometry_census::GeometryPositionLimit;
    use andromeda_ngsi_ld_number::json_value::value_census::JsonValueLimit;
    use andromeda_ngsi_ld_representation::{
        compact_node::{bounded_piece::BoundedPiece, context_reading::ContextReading},
        payload_budget::PayloadBudgetExceeded,
        value_budget::{Spent, ValueBudget},
    };
    use sonic_rs::{Object, Value, json};
    use std::num::NonZeroUsize;

    fn bounds(entity_values: usize) -> DecodeBounds {
        DecodeBounds::new(
            GeometryPositionLimit::new(NonZeroUsize::new(1_000_000).expect("a positive limit")),
            JsonValueLimit::new(NonZeroUsize::new(entity_values).expect("a positive limit")),
        )
    }

    /// What the reading of `text` keeps against a budget of `limit` values,
    /// where one is given, up to where it stops; a request refuses a body it
    /// stops short of.
    fn read(text: &str, limit: Option<usize>) -> Entity<AttributeValue> {
        let reading = ContextReading::keyword_spellings();
        let raw = RawJson::validated(text.to_owned()).expect("JSON");
        match limit {
            Some(limit) => {
                let budget = ValueBudget::new(bounds(limit).entity_values());
                <Entity>::read_node(reading.read(BoundedPiece::new(raw.piece(), bounds(limit).geometry_positions(), &budget)))
            }
            None => <Entity>::from_request_text(text.as_bytes(), reading),
        }
        .expect("the entity reads")
    }

    /// Clause 6.3.2: a body the reading stops short of is certain to hold an
    /// entity over its value limit, so it is refused as the count refuses
    /// one; a body read whole is read as it would be without bounds.
    #[test]
    fn a_body_the_reading_stops_short_of_is_refused_over_the_entity_value_limit() {
        let refusal = read_within_bounds::<Entity>(attributes(50).as_bytes(), ContextReading::keyword_spellings(), bounds(10)).expect_err("the body is cut");
        assert!(
            matches!(
                &refusal,
                BoundedReadFailure::OverBudget(PayloadBudgetExceeded::EntityJsonValues { limit }) if limit.get() == 10
            ),
            "{refusal:?}"
        );
        let whole =
            read_within_bounds::<Entity>(attributes(50).as_bytes(), ContextReading::keyword_spellings(), bounds(1_000)).expect("the body is read whole");
        pretty_assertions::assert_eq!(whole.attrs.len(), 50);
    }

    fn property() -> Value {
        json!({"type": "Property", "value": 1})
    }

    fn entity_with(members: impl IntoIterator<Item = (String, Value)>) -> String {
        let mut entity = Object::new();
        entity.insert("id", json!("urn:ngsi-ld:T:1"));
        entity.insert("type", json!("T"));
        for (name, member) in members {
            entity.insert(&name, member);
        }
        Value::from(entity).to_string()
    }

    fn attributes(count: usize) -> String {
        entity_with((0..count).map(|index| (format!("a{index}"), property())))
    }

    #[test]
    fn attributes_past_the_limit_are_cut_and_the_identity_is_still_read() {
        let entity = read(&attributes(50), Some(10));
        assert!(entity.attrs.len() < 50, "{}", entity.attrs.len());
        assert!(!entity.attrs.is_empty());
    }

    #[test]
    fn attributes_within_the_limit_are_read_whole() {
        pretty_assertions::assert_eq!(read(&attributes(50), Some(1_000)).attrs.len(), 50);
    }

    #[test]
    fn attributes_without_bounds_are_read_whole() {
        pretty_assertions::assert_eq!(read(&attributes(50), None).attrs.len(), 50);
    }

    #[test]
    fn the_instances_of_an_attribute_past_the_limit_are_cut() {
        let text = entity_with([("a".to_owned(), Value::from(vec![property(); 60]))]);
        let AttributeValue::Multiple(instances) = &read(&text, Some(10)).attrs["a"] else {
            panic!("an array of instances");
        };
        assert!(instances.len() < 60, "{}", instances.len());
    }

    #[test]
    fn the_sub_attributes_of_an_instance_past_the_limit_are_cut() {
        let mut instance = property();
        for index in 0..60 {
            instance[format!("s{index}").as_str()] = property();
        }
        let text = entity_with([("a".to_owned(), instance)]);
        let AttributeValue::Single(attribute) = &read(&text, Some(10)).attrs["a"] else {
            panic!("one instance");
        };
        let Attribute::Property(property) = attribute.as_ref() else {
            panic!("a Property");
        };
        assert!(property.common.sub_attributes.len() < 60, "{}", property.common.sub_attributes.len());
    }

    /// An attribute written again replaces the earlier one, so only the last
    /// is what the entity holds and what the budget is spent on. Each `a`
    /// costs the budget 21 (the member and ten instances of two), so the four
    /// would spend 84 of the 51 a limit of 50 admits; the entity kept, `a` and
    /// `z`, counts 38 values and is within the limit.
    #[test]
    fn an_attribute_written_again_gives_back_what_the_replaced_one_was_recorded_for() {
        let text = format!(
            r#"{{"id":"urn:ngsi-ld:T:1","type":"T",{repeated},"z":{{"type":"Property","value":1}}}}"#,
            repeated = vec![format!(r#""a":{}"#, Value::from(vec![property(); 10])); 4].join(",")
        );
        let entity = read(&text, Some(50));
        assert!(entity.attrs.contains_key("z"));
        pretty_assertions::assert_eq!(entity.attrs.len(), 2);
        let AttributeValue::Multiple(instances) = &entity.attrs["a"] else {
            panic!("an array of instances");
        };
        pretty_assertions::assert_eq!(instances.len(), 10);
    }

    /// Under a limit of 1,000 values, an entity holds at most 333 concise
    /// attributes (each the member, its instance and its value), 499
    /// instances listed by one member (each the instance and its value), and
    /// 332 concise sub-attributes beside the instance holding them. The
    /// reading keeps one element more than each and stops, every element
    /// charged what the count is certain to make of it: a member one, an
    /// instance of the entity model two.
    #[test]
    fn the_reading_stops_one_element_past_what_an_entity_within_the_limit_holds() {
        let concise = read(&entity_with((0..3_000).map(|index| (format!("a{index}"), Value::from(index)))), Some(1_000));
        pretty_assertions::assert_eq!(concise.attrs.len(), 334);

        let listed = read(&entity_with([("a".to_owned(), Value::from(vec![property(); 3_000]))]), Some(1_000));
        let AttributeValue::Multiple(instances) = &listed.attrs["a"] else {
            panic!("an array of instances");
        };
        pretty_assertions::assert_eq!(instances.len(), 500);

        let mut instance = property();
        for index in 0..3_000 {
            instance[format!("s{index}").as_str()] = Value::from(index);
        }
        let nested = read(&entity_with([("a".to_owned(), instance)]), Some(1_000));
        let AttributeValue::Single(attribute) = &nested.attrs["a"] else {
            panic!("one instance");
        };
        let Attribute::Property(property) = attribute.as_ref() else {
            panic!("a Property");
        };
        pretty_assertions::assert_eq!(property.common.sub_attributes.len(), 333);
    }

    #[test]
    fn a_recorded_element_spends_the_budget_and_a_refund_gives_it_back() {
        let raw = RawJson::validated("{}".to_owned()).expect("JSON");
        let budget = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::MIN));
        let node = BoundedPiece::new(raw.piece(), GeometryPositionLimit::new(NonZeroUsize::MIN), &budget);
        let before = mark(node);
        spend(node, Recorded::Member);
        spend(node, Recorded::Member);
        assert!(is_spent(node));
        refund(node, spent_since(node, before));
        assert!(!is_spent(node));
    }

    /// A budget of one value and one more holds one typed instance of two
    /// values, and two elements of one value each.
    #[test]
    fn the_room_left_is_counted_in_elements_of_the_kind_recorded() {
        let raw = RawJson::validated("{}".to_owned()).expect("JSON");
        let budget = ValueBudget::new(JsonValueLimit::new(NonZeroUsize::MIN));
        let node = BoundedPiece::new(raw.piece(), GeometryPositionLimit::new(NonZeroUsize::MIN), &budget);
        pretty_assertions::assert_eq!(room(node, Recorded::TypedInstance), Some(1));
        pretty_assertions::assert_eq!(room(node, Recorded::Instance), Some(2));
        spend(node, Recorded::TypedInstance);
        assert!(is_spent(node));
        pretty_assertions::assert_eq!(room(node, Recorded::Member), Some(0));
    }

    #[test]
    fn a_node_without_a_budget_is_never_spent() {
        let raw = RawJson::validated("{}".to_owned()).expect("JSON");
        let node = raw.piece();
        spend(node, Recorded::TypedInstance);
        assert!(!is_spent(node));
        pretty_assertions::assert_eq!(room(node, Recorded::Member), None);
        pretty_assertions::assert_eq!(spent_since(node, mark(node)), Spent::default());
    }
}
