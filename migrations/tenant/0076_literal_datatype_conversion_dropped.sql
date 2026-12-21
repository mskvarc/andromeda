-- ============================================================================
-- 0076: Literal datatype conversion dropped
-- ============================================================================
-- Every branch holds its values under the kind and in the spelling their own
-- datatype gives them, so nothing calls a function of the
-- `literal_datatype_conversion` schema again. They are dropped in one
-- statement, as some of them call others, and the schema after them without
-- `cascade`, so a function left out of the list fails the migration rather
-- than outlive the conversion.
-- ============================================================================
drop function literal_datatype_conversion.state_holds_candidate, literal_datatype_conversion.converted_state, literal_datatype_conversion.converted_instances, literal_datatype_conversion.converted_instance, literal_datatype_conversion.tree_holds_candidate, literal_datatype_conversion.converted_elements, literal_datatype_conversion.converted_element, literal_datatype_conversion.is_candidate, literal_datatype_conversion.converted_scalar, literal_datatype_conversion.respelled, literal_datatype_conversion.committed_text, literal_datatype_conversion.declared_text, literal_datatype_conversion.finite_floating_text, literal_datatype_conversion.boolean_of, literal_datatype_conversion.number_of, literal_datatype_conversion.integer_range, literal_datatype_conversion.name_of, literal_datatype_conversion.number_spelling, literal_datatype_conversion.data_type;

drop schema literal_datatype_conversion;
