//! What an Entity a temporal read finds no history of stands for.
//!
//! Two steps reduce an Entity after it was selected: clause 5.7.4.4 applies
//! `datasetId` at step S8, which removes "all Attributes without remaining
//! Attribute instances" and never the Entity, and clause 5.7.4.5 reduces it to
//! the members its projection defines. Either can leave a selected Entity no
//! Attribute, and it still answers with its `id` or `type` unless the
//! projection takes both away.

use crate::read::dataset_step::DatasetStep;
use andromeda_ngsi_ld_query::{projection::expanded_projection_term::ExpandedProjectionTerm, temporal::compiled::CompiledTemporalQuery};

/// Whether an Entity no history was read of is part of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmptiedEntity {
    /// The window selects no history of it, or its projection keeps neither
    /// its `id` nor its `type`, so nothing of it is left to answer with.
    LeftOut,
    /// A step after the selection may have left it no Attribute, and it keeps
    /// its `id` or `type`.
    Answered,
}

impl EmptiedEntity {
    /// What such an Entity stands for under the compiled read.
    pub(crate) fn of(compiled: &CompiledTemporalQuery) -> EmptiedEntity {
        let projection = &compiled.projection;
        let reduced = !projection.is_empty() || DatasetStep::of(compiled) == DatasetStep::Present;
        if reduced && (projection.keeps(&ExpandedProjectionTerm::Id) || projection.keeps(&ExpandedProjectionTerm::Type)) {
            EmptiedEntity::Answered
        } else {
            EmptiedEntity::LeftOut
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::read::emptied_entity::EmptiedEntity;
    use andromeda_ngsi_ld_lexicon::{temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::{
        dataset_selector::DatasetSelector,
        entity_selection::EntitySelection,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
        temporal::{compiled::CompiledTemporalQuery, instance_selection::InstanceSelection, representation::Representation, window::TemporalWindow},
    };
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use pretty_assertions::assert_eq;

    fn compiled() -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(EntitySelection::builder().build())
            .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).build())
            .instances(InstanceSelection::builder().build())
            .representation(
                Representation::builder()
                    .format(TemporalFormat::AggregatedValues)
                    .sys_attrs(SysAttrsInclusion::Strip)
                    .build(),
            )
            .build()
    }

    #[test]
    fn an_entity_nothing_reduces_is_left_out() {
        assert_eq!(EmptiedEntity::of(&compiled()), EmptiedEntity::LeftOut);
    }

    #[test]
    fn an_entity_a_dataset_or_a_projection_reduces_is_answered() {
        let mut narrowed = compiled();
        narrowed.instances.dataset_id_filter = vec!["@none".parse::<DatasetSelector>().expect("a valid dataset selector")];
        assert_eq!(EmptiedEntity::of(&narrowed), EmptiedEntity::Answered);
        let mut projected = compiled();
        projected.projection = ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id]).build();
        assert_eq!(EmptiedEntity::of(&projected), EmptiedEntity::Answered);
    }

    /// Clause 5.7.4.5: an Entity left neither Attribute nor `id` nor `type`
    /// has no member to answer with.
    #[test]
    fn an_entity_whose_projection_takes_its_id_and_type_is_left_out() {
        let mut projected = compiled();
        projected.instances.dataset_id_filter = vec!["@none".parse::<DatasetSelector>().expect("a valid dataset selector")];
        projected.projection = ExpandedProjection::builder()
            .omit(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type])
            .build();
        assert_eq!(EmptiedEntity::of(&projected), EmptiedEntity::LeftOut);
    }
}
