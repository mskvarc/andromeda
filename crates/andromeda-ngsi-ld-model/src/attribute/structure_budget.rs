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

use crate::{
    attribute::{instance::Attribute, one_or_many::OneOrMany, value_member::ValueMember},
    node_refusal::NodeReadError,
};
use andromeda_json_literal::piece::JsonKind;
use andromeda_ngsi_ld_representation::{
    compact_node::CompactNode,
    value_budget::{BudgetMark, BudgetStanding, Spent, ValueBudget},
};

/// An element of an entity's structure the reading records, by the values
/// the count of the entity is certain to make of it alone, apart from the
/// elements below it, which are recorded on their own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Recorded {
    /// The document itself, counted as one value whatever it holds.
    Document,
    /// An attribute or sub-attribute member, counted as one value whatever
    /// it holds: the NGSI-LD Null in its place is one.
    Member,
    /// An instance counted for itself alone.
    Instance,
    /// An instance of the entity model, counted as itself and the family the
    /// expansion always writes for it, before what it holds is read
    /// ([`spend_contents`]).
    TypedInstance,
}

impl Recorded {
    /// The values the count is certain to make of the element.
    const fn values(self) -> usize {
        match self {
            Recorded::Document | Recorded::Member | Recorded::Instance => 1,
            Recorded::TypedInstance => 2,
        }
    }
}

/// The instance of the entity model `read` reads from `node`, recorded as a
/// [`Recorded::TypedInstance`] before it is read and its contents once it is.
///
/// # Errors
///
/// Returns the refusal of `read`.
pub(crate) fn typed_instance<'n, N: CompactNode<'n>>(node: N, read: impl FnOnce() -> Result<Attribute, NodeReadError>) -> Result<Attribute, NodeReadError> {
    spend(node, Recorded::TypedInstance);
    read().inspect(|instance| spend_contents(node, instance))
}

/// Record what the instance `instance`, read from `node` once it was recorded
/// as a [`Recorded::TypedInstance`], holds beside itself and its family.
pub(crate) fn spend_contents<'n, N: CompactNode<'n>>(node: N, instance: &Attribute) {
    if let Some(budget) = node.value_budget() {
        budget.spend_structure(contents(instance));
    }
}

/// The values the count is certain to make of what `instance` holds beside
/// itself and its family: one for each system member it carries, which the
/// expansion writes as it is, and one for a value the count makes a value of
/// whatever it holds. Its own sub-attributes are recorded as they are read.
fn contents(instance: &Attribute) -> usize {
    let common = instance.common();
    let members = [
        common.dataset_id.is_some(),
        common.observed_at.is_some(),
        common.expires_at.is_some(),
        common.deleted_at.is_some(),
        common.instance_id.is_some(),
    ];
    members.into_iter().filter(|carried| *carried).count() + usize::from(has_counted_value(instance))
}

/// Whether the count is certain to make a value of the value `instance`
/// holds: a geometry, a language map, a list and an object list are counted
/// however much they hold, one object or one term once, and a Property value
/// once when it is a string, a number or a boolean. An array or an object
/// may expand to nothing, as may a JSON literal, and a member held as written
/// is the JSON-LD processor's to expand.
fn has_counted_value(instance: &Attribute) -> bool {
    match instance {
        Attribute::Property(property) => property
            .value
            .read()
            .is_some_and(|value| matches!(value.literal().piece().kind(), JsonKind::Boolean | JsonKind::Number | JsonKind::String)),
        Attribute::Relationship(relationship) => matches!(relationship.object, ValueMember::Read(OneOrMany::One(_))),
        Attribute::VocabProperty(vocab) => matches!(vocab.vocab, ValueMember::Read(OneOrMany::One(_))),
        Attribute::GeoProperty(geo) => !geo.value.is_redefined(),
        Attribute::LanguageProperty(language) => !language.language_map.is_redefined(),
        Attribute::ListProperty(list) => !list.value_list.is_redefined(),
        Attribute::ListRelationship(list) => !list.object_list.is_redefined(),
        Attribute::JsonProperty(_) => false,
    }
}

/// Record `values`, what the count is certain to make of a member of the
/// document's own, in place of `replaced`, what it was certain to make of the
/// member of the same name the later one replaces.
pub(crate) fn respend<'n, N: CompactNode<'n>>(node: N, replaced: usize, values: usize) {
    if let Some(budget) = node.value_budget() {
        budget.refund_structure(replaced);
        budget.spend_structure(values);
    }
}

/// Run `read`, which records the elements of a document the count admits
/// apart from the one `node` belongs to, held to the same limit (a reified
/// Scope beside its Temporal Evolution), and return what it read with the
/// standing of that document.
pub(crate) fn apart<'n, N: CompactNode<'n>, T>(node: N, read: impl FnOnce() -> T) -> (T, BudgetStanding) {
    match node.value_budget() {
        Some(budget) => budget.apart(read),
        None => (read(), BudgetStanding::Within),
    }
}

/// Hold the entity `node` belongs to to the standing of a document read
/// [`apart`] beside it.
pub(crate) fn carry<'n, N: CompactNode<'n>>(node: N, standing: BudgetStanding) {
    if let Some(budget) = node.value_budget() {
        budget.carry(standing);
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
    /// costs the budget 31 (the member and ten instances of three: the
    /// instance, its family and its value), so the four would spend 124 of the
    /// 51 a limit of 50 admits; the entity kept, `a` and `z`, counts 38 values
    /// with the entity, its `id` and its `type`, and is within the limit.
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

    /// Under a limit of 1,000 values, an entity counts three values of its
    /// own (itself, its `id` and its `type`) and holds at most 249 concise
    /// attributes (each the member, its instance, the instance's family and
    /// its value), 332 instances listed by one member (each the instance, its
    /// family and its value), and 248 concise sub-attributes beside the
    /// instance holding them. The reading charges every element what the
    /// count is certain to make of it but leaves the entity's own three
    /// values uncharged, so it stops within two elements past each.
    #[test]
    fn the_reading_stops_two_elements_past_what_an_entity_within_the_limit_holds() {
        let concise = read(&entity_with((0..3_000).map(|index| (format!("a{index}"), Value::from(index)))), Some(1_000));
        pretty_assertions::assert_eq!(concise.attrs.len(), 251);

        let listed = read(&entity_with([("a".to_owned(), Value::from(vec![property(); 3_000]))]), Some(1_000));
        let AttributeValue::Multiple(instances) = &listed.attrs["a"] else {
            panic!("an array of instances");
        };
        pretty_assertions::assert_eq!(instances.len(), 334);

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
        pretty_assertions::assert_eq!(property.common.sub_attributes.len(), 250);
    }

    /// The count makes a value of an instance's system members and of a value
    /// every reading of which it counts; a value that may expand to nothing
    /// (an array, an object, a JSON literal) is left uncharged.
    #[test]
    fn an_instance_is_charged_its_system_members_and_a_value_the_count_always_counts() {
        let charged = |instance: Value| {
            let raw = RawJson::validated(entity_with([("a".to_owned(), instance)])).expect("JSON");
            let budget = ValueBudget::new(bounds(1_000).entity_values());
            let read =
                <Entity>::read_node(ContextReading::keyword_spellings().read(BoundedPiece::new(raw.piece(), bounds(1_000).geometry_positions(), &budget)));
            assert!(read.is_ok(), "{read:?}");
            1_001 - budget.structure_left()
        };
        for (instance, values) in [
            (json!({"type": "Property", "value": 1}), 4),
            (json!({"type": "Property", "value": "a"}), 4),
            (json!({"type": "Property", "value": true}), 4),
            (json!({"type": "Property", "value": []}), 3),
            (json!({"type": "Property", "value": {"a": 1}}), 3),
            (
                json!({"type": "Property", "value": 1, "observedAt": "2030-01-01T00:00:00Z", "datasetId": "urn:ngsi-ld:Dataset:a", "expiresAt": "2030-01-01T00:00:00Z"}),
                7,
            ),
            (json!({"type": "Relationship", "object": "urn:ngsi-ld:T:2"}), 4),
            (json!({"type": "Relationship", "object": ["urn:ngsi-ld:T:2", "urn:ngsi-ld:T:3"]}), 3),
            (json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [0, 0]}}), 4),
            (json!({"type": "LanguageProperty", "languageMap": {"en": "a"}}), 4),
            (json!({"type": "VocabProperty", "vocab": "a"}), 4),
            (json!({"type": "ListProperty", "valueList": [1]}), 4),
            (json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:T:2"]}), 4),
            (json!({"type": "JsonProperty", "json": {"a": 1}}), 3),
        ] {
            pretty_assertions::assert_eq!(charged(instance.clone()), values, "{instance}");
        }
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
