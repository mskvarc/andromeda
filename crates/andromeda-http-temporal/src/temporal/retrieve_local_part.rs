//! What this broker holds of the entity a distributed retrieval names (clause
//! 5.7.3.4).

use andromeda_ngsi_ld_model::temporal::temporal_history::TemporalHistory;
use andromeda_temporal::{error::TemporalError, merged_parts::LocalPart};

/// The local part of a retrieved entity.
pub(crate) enum RetrievedLocalPart {
    /// This broker holds no part of it.
    Absent,
    /// The part, as the client asked for it.
    Held(Box<TemporalHistory>),
    /// The part is held, and its instances alone mix what a requested method
    /// cannot combine. Clause 5.7.3.4 aggregates the merge of every part, up
    /// to `lastN` of its instances, so the refusal stands only while no other
    /// part joins this one.
    Refused(TemporalError),
}

impl RetrievedLocalPart {
    /// Whether the aggregation of the merged entity reads the local part.
    pub(crate) const fn membership(&self) -> LocalPart {
        match self {
            RetrievedLocalPart::Absent => LocalPart::Excluded,
            RetrievedLocalPart::Held(_) | RetrievedLocalPart::Refused(_) => LocalPart::Included,
        }
    }

    /// The local part where no other part of the entity is aggregated with it.
    ///
    /// # Errors
    ///
    /// Returns the refusal of a part that cannot be aggregated on its own.
    pub(crate) fn decided_alone(self) -> Result<Option<TemporalHistory>, TemporalError> {
        match self {
            RetrievedLocalPart::Absent => Ok(None),
            RetrievedLocalPart::Held(history) => Ok(Some(*history)),
            RetrievedLocalPart::Refused(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{temporal::retrieve_local_part::RetrievedLocalPart, test_history::held_aggregates};
    use andromeda_temporal::{
        aggregation_conflict::AggregationConflict,
        error::TemporalError,
        merged_parts::LocalPart,
        port::history_reader::RecordedValueKind,
        temporal_validation_reason::TemporalValidationReason,
    };
    use sonic_rs::json;

    /// Clause 5.7.3.4 aggregates every part, a refused one included, whose
    /// refusal stands once no other part joins it.
    #[test]
    fn a_refused_part_joins_the_merge_and_refuses_on_its_own() {
        let refused = || {
            RetrievedLocalPart::Refused(TemporalError::Validation(TemporalValidationReason::MixedAggregation {
                attribute: "https://example.com/load".parse().expect("a valid attribute name"),
                conflict: AggregationConflict::ValueShapes {
                    first: RecordedValueKind::Number,
                    second: RecordedValueKind::String,
                },
            }))
        };
        pretty_assertions::assert_eq!(refused().membership(), LocalPart::Included);
        let error = refused().decided_alone().expect_err("the part cannot be aggregated on its own");
        assert!(error.refuses_the_aggregate(), "{error:?}");
    }

    #[test]
    fn a_part_that_is_held_or_absent_is_what_it_is_on_its_own() {
        let held = RetrievedLocalPart::Held(Box::new(held_aggregates(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": {"type": "Property", "avg": [[1, "2024-01-01T00:00:00Z", "2024-01-01T01:00:00Z"]]},
        }))));
        pretty_assertions::assert_eq!(held.membership(), LocalPart::Included);
        assert!(held.decided_alone().expect("a rendered part").is_some());
        pretty_assertions::assert_eq!(RetrievedLocalPart::Absent.membership(), LocalPart::Excluded);
        assert!(RetrievedLocalPart::Absent.decided_alone().expect("nothing held").is_none());
    }
}
