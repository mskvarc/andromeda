//! Whether an entity held in memory satisfies a geo-query (clause 4.10).

use crate::queried_entity::located_entity::LocatedEntity;
use andromeda_ngsi_ld_geometry::{planar::PlanarGeometry, relation::matches};
use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
use std::borrow::Borrow;

/// Whether `entity` satisfies `query` (clause 4.10).
///
/// Where the target `GeoProperty` has several `datasetId` instances, one of
/// them meeting the restriction is enough, and an entity conveying no
/// instance of it matches nothing. This is the same reading the SQL
/// rendering gives the clause with its correlated `EXISTS`, so a query and
/// the equivalent subscription cannot disagree about a multi-instance
/// `GeoProperty`. The reference geometry is the projection the query keeps,
/// so no entity projects it again.
pub fn geo_query_matches<'a, E: LocatedEntity<'a>>(query: &CompiledGeoQuery, entity: E) -> bool {
    geo_query_matches_projected(
        query,
        entity
            .geo_property_geometries(&query.geoproperty)
            .map(|subject| PlanarGeometry::project(&subject)),
    )
}

/// Whether one of `subjects`, the projected instances of the entity's
/// `GeoProperty` the query targets, satisfies `query` (clause 4.10).
///
/// The reading of [`geo_query_matches`] for a caller that projected the
/// instances already, such as a matcher judging one change against many
/// Subscriptions on one `GeoProperty`: no instance matches nothing (clause
/// 5.7.2.4). The instances are taken owned or borrowed, so the entity reading
/// projects each one only as far as the first match.
pub fn geo_query_matches_projected(query: &CompiledGeoQuery, subjects: impl IntoIterator<Item = impl Borrow<PlanarGeometry>>) -> bool {
    subjects.into_iter().any(|subject| matches(&query.georel, subject.borrow(), query.reference()))
}

#[cfg(test)]
mod tests {
    use crate::{
        geo_query::{geo_query_matches, geo_query_matches_projected},
        queried_entity::located_entity::LocatedEntity,
    };
    use andromeda_ngsi_ld_geometry::{form::GeometryForm, geo_rel::GeoRel, geometry::Geometry, planar::PlanarGeometry, position::Position};
    use andromeda_ngsi_ld_lexicon::attribute_iri::AttributeIri;
    use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
    use serde_json::json;
    use std::borrow::Cow;

    const CUSTOM_GEOPROPERTY: &str = "https://example.com/observationPoint";

    /// An entity holding the instances of its `GeoProperty` attributes as
    /// points, in order.
    struct PlacedEntity(Vec<(AttributeIri, GeometryForm)>);

    impl<'a> LocatedEntity<'a> for &'a PlacedEntity {
        fn geo_property_geometries(self, attribute: &AttributeIri) -> impl Iterator<Item = Cow<'a, GeometryForm>> {
            self.0.iter().filter(move |(name, _)| name == attribute).map(|(_, form)| Cow::Borrowed(form))
        }
    }

    /// An entity whose `geoproperty` carries one point instance per coordinate
    /// pair.
    fn entity_with_instances(geoproperty: &str, points: &[[f64; 2]]) -> PlacedEntity {
        let name: AttributeIri = geoproperty.parse().expect("an absolute IRI");
        PlacedEntity(
            points
                .iter()
                .map(|[longitude, latitude]| {
                    let position = Position::try_new(*longitude, *latitude, None).expect("a test position lies on the CRS84 axes");
                    (name.clone(), GeometryForm::Point(position))
                })
                .collect(),
        )
    }

    /// A `within` query over a small box around `(13.4, 52.5)`.
    fn within_berlin(geoproperty: &str) -> CompiledGeoQuery {
        CompiledGeoQuery::new(
            GeoRel::Within,
            serde_json::from_value::<Geometry>(json!({
                "type": "Polygon",
                "coordinates": [[[13.0, 52.0], [14.0, 52.0], [14.0, 53.0], [13.0, 53.0], [13.0, 52.0]]]
            }))
            .expect("polygon parses"),
            geoproperty.parse().expect("valid attribute name"),
        )
    }

    /// Clause 4.10: where a `GeoProperty` has several `datasetId` instances, one
    /// of them meeting the restriction is enough, whichever it is.
    #[test]
    fn any_instance_meeting_the_restriction_is_enough() {
        let query = within_berlin(CUSTOM_GEOPROPERTY);
        assert!(geo_query_matches(
            &query,
            &entity_with_instances(CUSTOM_GEOPROPERTY, &[[0.0, 0.0], [13.4, 52.5]])
        ));
        assert!(geo_query_matches(
            &query,
            &entity_with_instances(CUSTOM_GEOPROPERTY, &[[13.4, 52.5], [0.0, 0.0]])
        ));
    }

    #[test]
    fn an_entity_no_instance_of_which_meets_the_restriction_does_not_match() {
        let entity = entity_with_instances(CUSTOM_GEOPROPERTY, &[[0.0, 0.0], [1.0, 1.0]]);
        assert!(!geo_query_matches(&within_berlin(CUSTOM_GEOPROPERTY), &entity));
    }

    /// Clause 4.10: an Entity that does not convey the target `GeoProperty` is
    /// non-matching, whatever the relation, even `disjoint`, which an absent
    /// geometry would otherwise trivially satisfy.
    #[test]
    fn an_entity_conveying_no_instance_of_the_target_geoproperty_does_not_match() {
        let entity = entity_with_instances("https://example.com/somethingElse", &[[13.4, 52.5]]);
        assert!(!geo_query_matches(&within_berlin(CUSTOM_GEOPROPERTY), &entity));
        let mut disjoint = within_berlin(CUSTOM_GEOPROPERTY);
        disjoint.georel = GeoRel::Disjoint;
        assert!(!geo_query_matches(&disjoint, &entity));
    }

    /// The projections of the instances of `geoproperty` the entity holds.
    fn projected(entity: &PlacedEntity, geoproperty: &str) -> Vec<PlanarGeometry> {
        let name: AttributeIri = geoproperty.parse().expect("an absolute IRI");
        entity.geo_property_geometries(&name).map(|form| PlanarGeometry::project(&form)).collect()
    }

    /// The three fixtures above, read over projections the caller made.
    #[test]
    fn the_projected_reading_agrees_with_the_entity_reading() {
        let query = within_berlin(CUSTOM_GEOPROPERTY);
        let mut disjoint = within_berlin(CUSTOM_GEOPROPERTY);
        disjoint.georel = GeoRel::Disjoint;
        let cases = [
            (&query, entity_with_instances(CUSTOM_GEOPROPERTY, &[[0.0, 0.0], [13.4, 52.5]]), true),
            (&query, entity_with_instances(CUSTOM_GEOPROPERTY, &[[0.0, 0.0], [1.0, 1.0]]), false),
            (&disjoint, entity_with_instances("https://example.com/somethingElse", &[[13.4, 52.5]]), false),
        ];
        for (query, entity, expected) in cases {
            pretty_assertions::assert_eq!(geo_query_matches(query, &entity), expected);
            pretty_assertions::assert_eq!(geo_query_matches_projected(query, projected(&entity, CUSTOM_GEOPROPERTY)), expected);
        }
    }
}
