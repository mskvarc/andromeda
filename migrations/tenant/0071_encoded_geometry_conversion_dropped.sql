-- ============================================================================
-- 0071: Encoded geometry conversion dropped
-- ============================================================================
-- Every branch holds its GeoProperty values as geometries, so nothing calls a
-- function of the `encoded_geometry_conversion` schema again. They are
-- dropped in one statement, as some of them call others, and the schema
-- after them without `cascade`, so a function left out of the list fails the
-- migration rather than outlive the conversion.
-- ============================================================================
drop function encoded_geometry_conversion.state_holds_string, encoded_geometry_conversion.converted_state, encoded_geometry_conversion.converted_instances, encoded_geometry_conversion.converted_instance, encoded_geometry_conversion.converted_elements, encoded_geometry_conversion.converted_element, encoded_geometry_conversion.members_of, encoded_geometry_conversion.nearest_double, encoded_geometry_conversion.geometry_of, encoded_geometry_conversion.readable_json, encoded_geometry_conversion.shallow_text, encoded_geometry_conversion.valid_of, encoded_geometry_conversion.reach_of, encoded_geometry_conversion.polygon_holds_pole, encoded_geometry_conversion.ring_position, encoded_geometry_conversion.arc_latitudes, encoded_geometry_conversion.normalized, encoded_geometry_conversion.dot_product, encoded_geometry_conversion.cross_product, encoded_geometry_conversion.unit_vector;

drop schema encoded_geometry_conversion;
