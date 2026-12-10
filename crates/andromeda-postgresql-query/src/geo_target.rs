//! Where the instances of a geo-query's `GeoProperty` are stored (clause
//! 4.10).
//!
//! The default `location` has its default instance hoisted onto the search
//! row, where its own `GiST` indexes it beside the Entity's types. Every other
//! `GeoProperty` is read from its `current_attributes` instance rows through
//! the value-geometry index, and one the dictionary has never recorded is
//! conveyed by no Entity. The SQL of a geo-query and the planning of the
//! statements filtered by it both follow this one distinction.

use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};

/// Where the instances of a geo-query's `GeoProperty` are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoTarget {
    /// The default `location`, hoisted onto the location row, with the
    /// dictionary key of its instance rows, or `None` when the dictionary has
    /// never recorded it and no instance row exists.
    Location(Option<AttributeNameKey>),
    /// Any other `GeoProperty` the dictionary has recorded, whose instances are
    /// the `current_attributes` rows under this key.
    Instances(AttributeNameKey),
    /// A `GeoProperty` the dictionary has never recorded. Clause 4.10: an
    /// Entity that does not convey the target `GeoProperty` is non-matching,
    /// and an IRI with no `attribute_names` row is conveyed by no Entity at
    /// all.
    Unrecorded,
}

impl GeoTarget {
    /// Where the instances of `geo`'s `GeoProperty` are stored, by the keys
    /// `attribute_names` resolved.
    #[must_use]
    pub fn of(geo: &CompiledGeoQuery, attribute_names: &ResolvedNames<AttributeName>) -> GeoTarget {
        let key = attribute_names.get_str(geo.geoproperty.as_str());
        if geo.geoproperty.as_str() == LOCATION.as_str() {
            return GeoTarget::Location(key);
        }
        key.map_or(GeoTarget::Unrecorded, GeoTarget::Instances)
    }
}

#[cfg(test)]
mod tests {
    use crate::geo_target::GeoTarget;
    use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
    use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
    use andromeda_ngsi_ld_query::geo::compiled_geo_query::CompiledGeoQuery;
    use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, resolved_names::ResolvedNames};
    use pretty_assertions::assert_eq;

    /// A `GeoProperty` of the example vocabulary.
    const ZONE: &str = "https://example.com/zone";

    fn name(value: &str) -> AttributeName {
        value.parse().expect("valid attribute name")
    }

    /// The Entities whose `geoproperty` lies within a square.
    fn within_square(geoproperty: &str) -> CompiledGeoQuery {
        let square = serde_json::from_value::<Geometry>(serde_json::json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 40.0], [10.0, 40.0], [10.0, 50.0], [0.0, 50.0], [0.0, 40.0]]],
        }))
        .expect("square parses");
        CompiledGeoQuery::new(GeoRel::Within, square, geoproperty.parse().expect("valid attribute IRI"))
    }

    #[test]
    fn the_target_of_a_geo_query_is_where_its_instances_are_stored() {
        let recorded = ResolvedNames::from_pairs([(name(LOCATION.as_str()), AttributeNameKey::from(9)), (name(ZONE), AttributeNameKey::from(42))]);
        assert_eq!(
            GeoTarget::of(&within_square(LOCATION.as_str()), &recorded),
            GeoTarget::Location(Some(AttributeNameKey::from(9)))
        );
        assert_eq!(
            GeoTarget::of(&within_square(LOCATION.as_str()), &ResolvedNames::default()),
            GeoTarget::Location(None)
        );
        assert_eq!(GeoTarget::of(&within_square(ZONE), &recorded), GeoTarget::Instances(AttributeNameKey::from(42)));
        assert_eq!(
            GeoTarget::of(&within_square("https://example.com/neverRecorded"), &recorded),
            GeoTarget::Unrecorded
        );
    }
}
