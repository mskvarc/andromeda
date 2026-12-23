//! What an Entity stands for that the answer to a temporal query holds no
//! instance of (clause 5.7.4.4).
//!
//! Step S1 selects an Entity by the data its Attributes hold in the interval,
//! and the filters read every instance of it. The steps after them leave out
//! instances and never the Entity: step S8 keeps the named datasets and removes
//! "all Attributes without remaining Attribute instances", and the last step
//! includes in the representation of a selected Entity "only the Attribute
//! instances [...] which meet the temporal, query and geoquery restrictions".
//! The temperatures 10 and 35 together meet `temperature>20;temperature<30` and
//! neither meets it alone, so their Entity is selected and holds none of them.
//! Clause 5.7.4.5 then reduces the Entity to the members its projection defines.
//!
//! An Entity one of those steps leaves no instance is answered by its `id` and
//! `type`, as the count and the pages of the result include it. A query with
//! none of them leaves a selected Entity its instances, so one without any has
//! nothing in the interval. A Scope query selects Entities alone (clause 4.19),
//! so it is none of those steps.

use crate::{dataset_selector::DatasetSelector, projection::expanded_projection_term::ExpandedProjectionTerm, temporal::compiled::CompiledTemporalQuery};

/// Whether an Entity without an instance is part of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptiedEntity {
    /// It has nothing in the interval, or its projection keeps neither its `id`
    /// nor its `type`, so nothing of it is left to answer with.
    LeftOut,
    /// A step after its selection may have left it no instance, and it keeps its
    /// `id` or `type`.
    Answered,
}

impl EmptiedEntity {
    /// What one stands for in the answer of a holder that applied the values
    /// filter `q`, the geo-query `geo` and the `datasets` of a query to the
    /// Entities it holds, each as far as the query carries it.
    #[must_use]
    pub const fn narrowed_by<Q, G>(q: Option<&Q>, geo: Option<&G>, datasets: &[DatasetSelector]) -> EmptiedEntity {
        if q.is_some() || geo.is_some() || !datasets.is_empty() {
            EmptiedEntity::Answered
        } else {
            EmptiedEntity::LeftOut
        }
    }

    /// What one the store selected stands for under the compiled read, which
    /// reads no Attribute its projection leaves out.
    #[must_use]
    pub fn of(compiled: &CompiledTemporalQuery) -> EmptiedEntity {
        let CompiledTemporalQuery {
            entities,
            instances,
            projection,
            ..
        } = compiled;
        let narrowed = EmptiedEntity::narrowed_by(entities.q.as_ref(), entities.geo.as_ref(), &instances.dataset_id_filter);
        let reduced = narrowed == EmptiedEntity::Answered || !projection.is_empty();
        if reduced && (projection.keeps(&ExpandedProjectionTerm::Id) || projection.keeps(&ExpandedProjectionTerm::Type)) {
            EmptiedEntity::Answered
        } else {
            EmptiedEntity::LeftOut
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        dataset_selector::DatasetSelector,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        geo::compiled_geo_query::CompiledGeoQuery,
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm},
        temporal::{
            compiled::CompiledTemporalQuery,
            emptied_entity::EmptiedEntity,
            instance_selection::InstanceSelection,
            representation::Representation,
            window::TemporalWindow,
        },
    };
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
    use andromeda_ngsi_ld_lexicon::{temporal_format::TemporalFormat, time_prop::TimeProp};
    use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
    use pretty_assertions::assert_eq;
    use sonic_rs::json;

    fn compiled(entities: EntitySelection) -> CompiledTemporalQuery {
        CompiledTemporalQuery::builder()
            .entities(entities)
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

    fn temperature_between() -> CompiledFilter {
        let filter = "temperature>20;temperature<30".parse::<Filter<Written>>().expect("a clause 4.9 filter");
        CompiledFilter::new(EXAMPLE_NAMESPACE.expanded(filter).expect("the names expand"), LanguageMatching::TagEquality)
    }

    fn near_a_point() -> CompiledGeoQuery {
        let point = sonic_rs::from_value::<Geometry>(&json!({"type": "Point", "coordinates": [4.5, 52.5]})).expect("a point");
        CompiledGeoQuery::new(
            GeoRel::Within,
            point,
            "https://uri.etsi.org/ngsi-ld/location".parse().expect("a valid attribute name"),
        )
    }

    fn default_dataset() -> Vec<DatasetSelector> {
        vec!["@none".parse().expect("a valid dataset selector")]
    }

    /// A Scope query selects Entities and leaves out no instance (clause 4.19).
    #[test]
    fn an_entity_nothing_reduces_is_left_out() {
        assert_eq!(EmptiedEntity::of(&compiled(EntitySelection::default())), EmptiedEntity::LeftOut);
        let scoped = EntitySelection::builder().scope_q(Some("/Madrid".parse().expect("a valid scopeQ"))).build();
        assert_eq!(EmptiedEntity::of(&compiled(scoped)), EmptiedEntity::LeftOut);
    }

    /// Clause 5.7.4.4 represents "only the Attribute instances" which meet the
    /// "query and geoquery restrictions" of an Entity it has selected.
    #[test]
    fn an_entity_a_filter_leaves_no_instance_is_answered() {
        for (q, geo) in [
            (Some(temperature_between()), None),
            (None, Some(near_a_point())),
            (Some(temperature_between()), Some(near_a_point())),
        ] {
            let filtered = EntitySelection::builder().q(q).geo(geo).build();
            assert_eq!(EmptiedEntity::of(&compiled(filtered)), EmptiedEntity::Answered);
        }
    }

    #[test]
    fn an_entity_a_dataset_or_a_projection_reduces_is_answered() {
        let mut narrowed = compiled(EntitySelection::default());
        narrowed.instances.dataset_id_filter = default_dataset();
        assert_eq!(EmptiedEntity::of(&narrowed), EmptiedEntity::Answered);
        let mut projected = compiled(EntitySelection::default());
        projected.projection = ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id]).build();
        assert_eq!(EmptiedEntity::of(&projected), EmptiedEntity::Answered);
    }

    /// Clause 5.7.4.5: an Entity left neither Attribute nor `id` nor `type`
    /// has no member to answer with.
    #[test]
    fn an_entity_whose_projection_takes_its_id_and_type_is_left_out() {
        let mut projected = compiled(EntitySelection::builder().q(Some(temperature_between())).build());
        projected.instances.dataset_id_filter = default_dataset();
        projected.projection = ExpandedProjection::builder()
            .omit(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type])
            .build();
        assert_eq!(EmptiedEntity::of(&projected), EmptiedEntity::LeftOut);
    }
}
