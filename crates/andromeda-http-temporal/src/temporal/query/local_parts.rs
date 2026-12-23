//! The parts this broker holds of the entities of an aggregated query (clause
//! 5.7.4.4).

use crate::temporal::query::page_entities::stand_in;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::{error::TemporalError, refused_part::RefusedPart, service::TemporalRange};
use std::collections::HashSet;

/// What the local read of a query answered.
pub(crate) struct LocalParts {
    /// The entities it rendered.
    pub(crate) entities: Vec<TemporalHistory>,
    /// The entities it holds and refuses to aggregate on their own.
    pub(crate) refused: Vec<RefusedPart>,
    /// The entities it selected and left to be rendered from their merged
    /// instances.
    rendered_merged: Vec<Identifier>,
    /// The range of the page it rendered them on, when that stops short of the
    /// window (clause 6.3.10).
    pub(crate) range: Option<TemporalRange>,
}

impl LocalParts {
    /// The rendered `entities` on the page `range` reports, the `refused` ones
    /// and the ones `rendered_merged` of one local read.
    pub(crate) const fn new(
        entities: Vec<TemporalHistory>,
        refused: Vec<RefusedPart>,
        rendered_merged: Vec<Identifier>,
        range: Option<TemporalRange>,
    ) -> LocalParts {
        LocalParts {
            entities,
            refused,
            rendered_merged,
            range,
        }
    }

    /// The entities the local read selected a part of, whether it rendered,
    /// refused or left it to the merge: each holds an instance of the window,
    /// of an Attribute the query's `attrs` names when it has one (clause
    /// 5.7.4.4 step S1).
    pub(crate) fn held(&self) -> impl Iterator<Item = &Identifier> {
        self.entities
            .iter()
            .filter_map(TemporalHistory::id)
            .chain(self.refused.iter().map(|part| &part.entity_id))
            .chain(&self.rendered_merged)
    }

    /// Take out the refused parts of `entities`, which are on another page of the
    /// response and judged there. A bare entity stands for each in the merge that
    /// page is cut from.
    pub(crate) fn leave_refused_to_their_page(&mut self, entities: impl IntoIterator<Item = Identifier>) {
        let entities: HashSet<Identifier> = entities.into_iter().collect();
        let refused = self.refused.extract_if(.., |part| entities.contains(&part.entity_id));
        self.entities.extend(refused.map(|part| stand_in(part.entity_id)));
    }

    /// Take the refused parts out, once `merged` says which entities are
    /// aggregated over a source's part too: that aggregation judges them.
    ///
    /// # Errors
    ///
    /// Returns the refusal of the first refused part that is all there is of
    /// its entity, which clause 5.7.4.4 raises for the whole query.
    pub(crate) fn settle_refused(&mut self, merged: impl Fn(&Identifier) -> bool) -> Result<(), TemporalError> {
        let unmerged = self.refused.drain(..).find(|part| !merged(&part.entity_id));
        match unmerged {
            Some(part) => Err(part.error),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{temporal::query::local_parts::LocalParts, test_history::held_aggregates};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_temporal::{
        aggregation_conflict::AggregationConflict,
        error::TemporalError,
        port::history_reader::RecordedValueKind,
        refused_part::RefusedPart,
        temporal_validation_reason::TemporalValidationReason,
    };
    use sonic_rs::json;

    fn vehicle(number: u32) -> Identifier {
        format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
    }

    /// The local read of the vehicle 1, whose vehicle 2 mixes value shapes and
    /// whose vehicle 3 is rendered once merged.
    fn local() -> LocalParts {
        LocalParts::new(
            vec![held_aggregates(&json!({
                "id": vehicle(1).to_string(),
                "type": "Vehicle",
                "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]},
            }))],
            vec![RefusedPart {
                entity_id: vehicle(2),
                error: TemporalError::Validation(TemporalValidationReason::MixedAggregation {
                    attribute: "https://example.com/load".parse().expect("a valid attribute name"),
                    conflict: AggregationConflict::ValueShapes {
                        first: RecordedValueKind::Number,
                        second: RecordedValueKind::String,
                    },
                }),
            }],
            vec![vehicle(3)],
            None,
        )
    }

    #[test]
    fn every_part_the_local_read_selected_is_held() {
        pretty_assertions::assert_eq!(local().held().collect::<Vec<_>>(), vec![&vehicle(1), &vehicle(2), &vehicle(3)]);
    }

    /// A part of another page is judged there and keeps its place in the merge.
    #[test]
    fn a_refused_part_of_another_page_refuses_nothing_on_this_one() {
        let mut local = local();
        local.leave_refused_to_their_page([vehicle(1), vehicle(2)]);
        assert!(local.settle_refused(|_| false).is_ok());
        pretty_assertions::assert_eq!(local.held().collect::<Vec<_>>(), vec![&vehicle(1), &vehicle(2), &vehicle(3)]);
    }

    /// Clause 5.7.4.4 judges the merged entity, so a refused part stands for
    /// the query's refusal only while no other part joins it.
    #[test]
    fn a_refused_part_refuses_the_query_unless_another_part_joins_it() {
        let error = local().settle_refused(|_| false).expect_err("vehicle 2 is held here alone");
        assert!(error.refuses_the_aggregate(), "{error:?}");
        let mut joined = local();
        joined
            .settle_refused(|entity_id| *entity_id == vehicle(2))
            .expect("another part of vehicle 2 joins");
        pretty_assertions::assert_eq!(joined.held().collect::<Vec<_>>(), vec![&vehicle(1), &vehicle(3)]);
    }
}
