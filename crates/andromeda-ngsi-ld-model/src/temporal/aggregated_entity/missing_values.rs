//! Where a method of an aggregated attribute obtained no value, and leaving out
//! the methods nobody asked for, or the reader of an aggregate asked for on its
//! own account.
//!
//! A period a method obtains no value for has no triple of that method (clause
//! 4.5.0 rules null out as a value), so an aggregate says where one is missing
//! only by what stands beside it: the triples of the other methods and the
//! periods a peer names without a value. `totalCount` counts every instance
//! whatever its data type (Tables 4.5.19.1-1 to 4.5.19.1-3), so beside it none
//! goes unnoticed.

use crate::temporal::aggregated_entity::{AggregatedAttribute, AggregatedTemporalEntity, AggregatedValues};
use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;

impl AggregatedValues {
    /// How many triples there are, at whatever depth.
    fn triple_count(&self) -> usize {
        match self {
            AggregatedValues::Triples(triples) => triples.len(),
            AggregatedValues::Grouped(groups) => groups.values().map(AggregatedValues::triple_count).sum(),
        }
    }
}

impl AggregatedAttribute {
    /// Whether `method` obtained no value for a period, or a group of one, the
    /// attribute is known to be aggregated over.
    #[must_use]
    pub fn lacks_value_of(&self, method: AggrMethod) -> bool {
        let counts = || self.aggregates.iter().map(|aggregate| (aggregate.method, aggregate.values.triple_count()));
        let obtained = counts().find(|(named, _)| *named == method).map_or(0, |(_, count)| count);
        let aggregated = counts().map(|(_, count)| count).fold(self.periods.len(), usize::max);
        obtained == 0 || obtained < aggregated
    }
}

impl AggregatedTemporalEntity {
    /// Take the aggregates of `method` out of every attribute, which keeps the
    /// periods it was aggregated over.
    pub fn remove_method(&mut self, method: AggrMethod) {
        self.retain_methods(|held| held != method);
    }

    /// Keep the aggregates of the methods `keep` admits alone. An attribute left
    /// without one keeps the periods it was aggregated over, which say that a value
    /// is missing.
    pub fn retain_methods(&mut self, keep: impl Fn(AggrMethod) -> bool) {
        for attribute in self.attrs.values_mut().flatten() {
            attribute.aggregates.retain(|aggregate| keep(aggregate.method));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::temporal::aggregated_entity::AggregatedTemporalEntity;
    use andromeda_json_literal::raw_json::RawJson;
    use andromeda_ngsi_ld_lexicon::aggr_method::AggrMethod;
    use pretty_assertions::assert_eq;
    use sonic_rs::{Value, json};

    const EIGHT: &str = "2026-11-06T08:00:00Z";
    const NINE: &str = "2026-11-06T09:00:00Z";
    const TEN: &str = "2026-11-06T10:00:00Z";

    /// The Room a source answers with `level` as its one attribute.
    fn room(level: &Value) -> AggregatedTemporalEntity {
        let document = json!({"id": "urn:ngsi-ld:Room:1", "type": "Room", "level": level}).to_string();
        let raw = RawJson::validated(document).expect("raw JSON");
        AggregatedTemporalEntity::from_node(raw.piece()).expect("an aggregated entity")
    }

    /// A value is missing where another method, or a period named without one,
    /// says that instances were aggregated; a method without any triple, or
    /// left out of the answer, lacks one whatever stands beside it.
    #[test]
    fn a_method_lacks_a_value_where_something_beside_it_was_aggregated() {
        for (level, lacking) in [
            (json!({"type": "Property", "avg": [[5, EIGHT, NINE]]}), false),
            (json!({"type": "Property", "avg": []}), true),
            (json!({"type": "Property", "max": [["Lab", EIGHT, NINE]]}), true),
            (json!({"type": "Property", "avg": [[5, NINE, TEN]], "totalCount": [[1, NINE, TEN]]}), false),
            (
                json!({"type": "Property", "avg": [[5, NINE, TEN]], "totalCount": [[1, EIGHT, NINE], [1, NINE, TEN]]}),
                true,
            ),
            (json!({"type": "Property", "avg": [[null, EIGHT, NINE], [5, NINE, TEN]]}), true),
            (
                json!({"type": "Property", "avg": {"KGM": [[5, EIGHT, NINE]], "GRM": [[7, EIGHT, NINE]]}, "totalCount": {"KGM": [[1, EIGHT, NINE]], "GRM": [[1, EIGHT, NINE]]}}),
                false,
            ),
            (
                json!({"type": "Property", "avg": {"KGM": [[5, EIGHT, NINE]], "@none": []}, "totalCount": {"KGM": [[1, EIGHT, NINE]], "@none": [[1, EIGHT, NINE]]}}),
                true,
            ),
        ] {
            assert_eq!(room(&level).attrs["level"][0].lacks_value_of(AggrMethod::Avg), lacking, "{level}");
        }
    }

    #[test]
    fn a_removed_method_leaves_the_other_ones_and_the_periods() {
        let mut entity = room(&json!({"type": "Property", "avg": [[5, NINE, TEN]], "totalCount": [[1, EIGHT, NINE], [1, NINE, TEN]]}));
        entity.remove_method(AggrMethod::TotalCount);
        let level = &entity.attrs["level"][0];
        assert_eq!(
            level.aggregates.iter().map(|aggregate| aggregate.method).collect::<Vec<_>>(),
            vec![AggrMethod::Avg]
        );
        assert_eq!(level.periods.len(), 2);
    }
}
