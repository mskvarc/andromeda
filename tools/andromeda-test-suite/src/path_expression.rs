//! A `JSONPath` (IETF RFC 9535) expression, parsed once and run over a [`PathNode`] document.
//!
//! The parser and the interpreter are `jsonpath-rust`'s: filters, wildcards, descendant segments, the `length` and
//! `count` functions and quoted member names all come from it.

use crate::path_node::PathNode;
use derive_more::Display;
use jsonpath_rust::{
    parser::{errors::JsonPathError, parse_json_path},
    query::js_path_vals,
};
use std::str::FromStr;
use thiserror::Error;

/// The text of a `JSONPath` expression, as written.
#[derive(Clone, Debug, Display)]
pub struct ExpressionText(String);

impl ExpressionText {
    /// The expression as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A parsed `JSONPath` expression.
#[derive(Clone, Debug)]
pub struct PathExpression {
    /// The expression as written; the interpreter reads it from there.
    text: ExpressionText,
}

/// Why an expression cannot be parsed or run.
#[derive(Debug, Error)]
#[error("{expression} is not a JSONPath that can be run: {source}")]
pub struct PathExpressionError {
    /// The expression.
    expression: ExpressionText,
    /// What the parser or the interpreter says.
    source: JsonPathError,
}

impl PathExpression {
    /// The nodes of `document` the expression selects, in document order.
    ///
    /// # Errors
    ///
    /// Returns the interpreter's error when the expression cannot be run over the document.
    pub fn select<'document>(&self, document: &'document PathNode) -> Result<Vec<&'document PathNode>, PathExpressionError> {
        js_path_vals(self.text.as_str(), document).map_err(|source| PathExpressionError {
            // clone: the error owns the expression after the call returns
            expression: self.text.clone(),
            source,
        })
    }

    /// The expression as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }
}

impl FromStr for PathExpression {
    type Err = PathExpressionError;

    fn from_str(text: &str) -> Result<PathExpression, PathExpressionError> {
        let text = ExpressionText(text.to_owned());
        parse_json_path(text.as_str()).map_err(|source| PathExpressionError {
            // clone: the error owns the expression, which the parsed expression keeps
            expression: text.clone(),
            source,
        })?;
        Ok(PathExpression { text })
    }
}

#[cfg(test)]
mod tests {
    use crate::{path_expression::PathExpression, path_node::PathNode};
    use googletest::prelude::*;

    /// Every distinct expression of the suite that is more than a plain path of names and indexes, written as the tests write
    /// them, with a namespace spelled `ns` and a number spelled `2`.
    const FILTER_WILDCARD_RECURSION_AND_QUOTED_NAME_EXPRESSIONS: [&str; 152] = [
        "$.*.value",
        "$..['@base']",
        "$..datasetId",
        "$.breaks.valueList[0]['@value']",
        "$.closings.valueList[0]['@value']",
        "$.closings.valueList[1]['@value']",
        "$.contextSourceExtras['@context']",
        "$.data['@context']",
        "$.data[0].category.*",
        "$.data[0].config.*",
        "$.data[0].hasRooms.objectList[0].*",
        "$.data[0].hasRooms.previousObjectList[0].*",
        "$.data[0].hasRooms.previousObjectList[1].*",
        "$.data[0].hosts[*].datasetId",
        "$.data[0].hosts[*].value",
        "$.data[0].hosts[?@.object != 'urn:ngsi-ld:null']",
        "$.data[0].hosts[?@.type != 'Relationship']",
        "$.data[0].label.*",
        "$.data[0].name.*",
        "$.data[0].name.languageMap['@none']",
        "$.data[0].name.previousLanguageMap.*",
        "$.data[0].name.previousValue.*",
        "$.data[0].name.value.*",
        "$.data[0].owner.dataset['@none']",
        "$.data[0].owner.dataset['ns']",
        "$.data[0].owner.dataset['urn:ngsi-ld:Dataset:ns-gps']",
        "$.data[0].refBuilding.*",
        "$.data[0].refRooms.*",
        "$.data[0].speed.*",
        "$.data[0].speed[?(@.datasetId == 'urn:ngsi-ld:Dataset:ns-ns' && @.value == 'urn:ngsi-ld:null')]",
        "$.data[0].speed[?(@.datasetId == 'urn:ngsi-ld:Dataset:ns-ns' && @.value == 2)]",
        "$.data[0].speed[?(@.datasetId == 'urn:ngsi-ld:Dataset:ns-ns')]",
        "$.data[0].street.languageMap['@none']",
        "$.data[0].tags.*",
        "$.data[0].temperature.*",
        "$.data[0].temperature.dataset.*",
        "$.data[0].temperature.dataset['@none']",
        "$.data[0].temperature.dataset['ns']",
        "$.data[0]['ns']",
        "$.data[0]['ns'].value",
        "$.data[?(@.colour == 'urn:ngsi-ld:null')]",
        "$.data[?(@.colour)]",
        "$.data[?(@.fuel)]",
        "$.data[?(@.id == 'ns')]",
        "$.data[?(@.id == 'urn:ngsi-ld:V:1')]",
        "$.data[?(@.id == 'urn:ngsi-ld:Vehicle:ns-ns' && @.speed.value == 2)]",
        "$.data[?(@.name)]",
        "$.data[?(@.owner == 'urn:ngsi-ld:null')]",
        "$.data[?length(@.speed) == 2]",
        "$.entities[?(@.type == 'Beta_ns')]",
        "$.hasRooms[?@.deletedAt].object",
        "$.hasRooms[?@.deletedAt].objectList",
        "$.hasRooms[?@.deletedAt].objectList[0]",
        "$.hasRooms[?@.deletedAt].previousObject",
        "$.label.dataset['@none'].en",
        "$.label.dataset['@none'].languageMap",
        "$.label.dataset['ns'].en",
        "$.o[*]",
        "$.openings.value[0]['@value']",
        "$.pressure.dataset['@none']",
        "$.pressure.dataset['ns']",
        "$.pressure.dataset['urn:ngsi-ld:Dataset:ns-secondary']",
        "$.scope[*].datasetId",
        "$.scope[*].instanceId",
        "$.sealed.ngsildproof['ngsi-ld:entityTypeSealed']",
        "$.speed..value",
        "$.speed.values[?(@[0] == 10 && @[1] == '2020-08-01T12:00:00Z')]",
        "$.speed.values[?(@[0] == 20 && @[1] == '2020-08-01T12:05:00Z')]",
        "$.speed.values[?(@[0] == 30 && @[1] == '2020-08-01T12:10:00Z')]",
        "$.speed.values[?(@[0] == 40 && @[1] == '2020-08-01T12:15:00Z')]",
        "$.speed[*].value",
        "$.speed[?(!@.datasetId)].avg[0][0]",
        "$.speed[?(@.datasetId == 'ns')]",
        "$.speed[?(@.datasetId == 'ns')].avg[0][0]",
        "$.speed[?(@.value == 25)].datasetId",
        "$.speed[?(@.value == 30)].datasetId",
        "$.speed[?(@.value == 30)].type",
        "$.speed[?(@.value == 30)].value",
        "$.starts.value[0]['@value']",
        "$.starts.value[1]['@value']",
        "$.temperature.*",
        "$['@context']",
        "$['@context']['ns']",
        "$['@type']",
        "$['ns'].value",
        "$['speed']['value']",
        "$[*].speed.value",
        "$[0].*",
        "$[0]['@context']",
        "$[0]['ns']",
        "$[1]['@context']",
        "$[1]['ns']",
        "$[?(@.csf == 'urn:ngsi-ld:null')]",
        "$[?(@.description == 'marker-two')]",
        "$[?(@.description == 'narrowed')]",
        "$[?(@.expiresAt == '2099-01-01T00:00:00Z')]",
        "$[?(@.expiresAt == 'urn:ngsi-ld:null')]",
        "$[?(@.expiresAt == null)]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-0')]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-1')]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-2')]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-3')]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-4')]",
        "$[?(@.id == 'urn:ngsi-ld:Bee:ns-5')]",
        "$[?(@.id == 'urn:ngsi-ld:Building:ns' && @.name.value == 'a')]",
        "$[?(@.id == 'urn:ngsi-ld:Sensor:ns-1' && @.v.value == 5)]",
        "$[?(@.id == 'urn:ngsi-ld:Sensor:ns-1' && @.v.value == 8)]",
        "$[?(@.id == 'urn:ngsi-ld:Sensor:ns-1')]",
        "$[?(@.id == 'urn:ngsi-ld:Sensor:ns-2')]",
        "$[?(@.id == 'urn:ngsi-ld:V:1')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-1' && @.type == 'Vehicle_ns')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-1')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-1')].partners.object[?(@ == 'urn:ngsi-ld:Partner:ns-1')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-1')].partners.object[?(@ == 'urn:ngsi-ld:Partner:ns-2')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-2' && @.type == 'Vehicle_ns')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-deleted')]",
        "$[?(@.id == 'urn:ngsi-ld:Vehicle:ns-hi')]",
        "$[?(@.id=='urn:ngsi-ld:ContextSourceRegistration:ns-2')]",
        "$[?(@.snapshotId == 'urn:ngsi-ld:Snapshot:ns-barrier')]",
        "$[?(@.snapshotId == 'urn:ngsi-ld:Snapshot:ns-deleted')]",
        "$[?(@.snapshotId == 'urn:ngsi-ld:Snapshot:ns-expired')]",
        "$[?(@.snapshotId == 'urn:ngsi-ld:Snapshot:ns-purged')]",
        "$[?(@.triggerReason == 'newlyMatching')]",
        "$[?(@.triggerReason == 'noLongerMatching')]",
        "$[?(@.triggerReason == 'updated')]",
        "$[?(@.triggerReason=='newlyMatching')]",
        "$[?(@.triggerReason=='noLongerMatching')]",
        "$[?(@.triggerReason=='updated')]",
        "$[?(@.type == 'Property')].value",
        "$[?(@.type == 'Query')]",
        "$[?(@.type == 'Relationship')].object",
        "$[?(@.type == 'Vehicle_ns')]",
        "$[?(@.type == 'https://uri.etsi.org/ngsi-ld/default-context/Vehicle_ns')]",
        "$[?(@.type == 'nsns')]",
        "$[?@.id=='ns'].id",
        "$[?count($.hasRooms.objectList[0].*)==1]",
        "$[?count($.hasRooms.objectList[1].*)==1]",
        "$[?count($.nested.*)==1]",
        "$[?count($.nested.*)==2]",
        "$[?count($.nested.json[0].*)==2]",
        "$[?count($.nested.json[1].*)==2]",
        "$[?count($.speed.meta.*)==2]",
        "$[?count($.speed.meta.json[0].*)==1]",
        "$[?count($.tickets.*)==1]",
        "$[?count($.tickets.*)==2]",
        "$[?count($.tickets.json[0].*)==2]",
        "$[?count($[0].*)==1]",
        "$[?count($[0].*)==2]",
        "$[?count($[1].*)==1]",
        "$[?count($[1].*)==2]",
        "$[?length($.owner[0].entity)==1]",
        "$[?length($.owner[1].entity)==1]",
    ];

    /// A sample of the plain paths of names and indexes the suite passes.
    const PLAIN_EXPRESSIONS: [&str; 29] = [
        "$.adjacent[1]",
        "$.csf",
        "$.data[0].config.value.level",
        "$.data[0].hasRooms.previousObjectList[1]",
        "$.data[0].location.type",
        "$.data[0].scope",
        "$.data[0].tags.value[0]",
        "$.data[0].temperature.type",
        "$.l",
        "$.label.languageMap",
        "$.locatedIn[1].entity",
        "$.management.cooldown",
        "$.management.timeout",
        "$.nested.json[1].z[1]",
        "$.notification.endpoint.uri",
        "$.owner",
        "$.refRooms.objectList",
        "$.speed.accuracy.observedAt",
        "$.speed.values[2][1]",
        "$.status.sumsq[0][0]",
        "$.tags.value[1]",
        "$.unitCode",
        "$.updated",
        "$.value",
        "$.watchedAttributes",
        "$[0].information",
        "$[0].label.languageMap",
        "$[0].route",
        "$[0].speed[2].observedAt",
    ];

    fn document(text: &str) -> Result<PathNode> {
        Ok(PathNode::parse(text.as_bytes())?)
    }

    fn selected(expression: &str, text: &str) -> Result<Vec<String>> {
        let document = document(text)?;
        let nodes = expression.parse::<PathExpression>().or_fail()?.select(&document).or_fail()?;
        Ok(nodes.iter().map(ToString::to_string).collect())
    }

    const ENTITIES: &str = r#"{"data":[{"id":"urn:ngsi-ld:V:1","name":{"type":"Property","value":"a"},"speed":[{"value":1,"datasetId":"urn:ngsi-ld:Dataset:ns-1"},{"value":2.5,"datasetId":"urn:ngsi-ld:Dataset:ns-2"}],"owner":"urn:ngsi-ld:null"},{"id":"urn:ngsi-ld:V:2","speed":{"value":3}}],"@context":["https://example.org/c"]}"#;

    #[gtest]
    fn every_expression_the_suite_passes_parses() {
        for expression in FILTER_WILDCARD_RECURSION_AND_QUOTED_NAME_EXPRESSIONS.iter().chain(&PLAIN_EXPRESSIONS) {
            expect_that!(expression.parse::<PathExpression>(), ok(anything()), "{expression}");
        }
    }

    #[gtest]
    fn an_expression_that_is_no_jsonpath_is_refused_with_the_expression_named() -> Result<()> {
        let refusal = "$SYS/a".parse::<PathExpression>().err().or_fail()?;
        verify_that!(refusal.to_string(), starts_with("$SYS/a is not a JSONPath"))
    }

    #[gtest]
    fn a_filter_on_a_member_selects_the_matching_item_only() -> Result<()> {
        let nodes = selected("$.data[?(@.id == 'urn:ngsi-ld:V:1')].id", ENTITIES)?;
        verify_that!(nodes, elements_are![eq(r#""urn:ngsi-ld:V:1""#)])
    }

    #[gtest]
    fn a_filter_on_the_existence_of_a_member_selects_the_items_that_hold_it() -> Result<()> {
        let nodes = selected("$.data[?(@.name)].id", ENTITIES)?;
        verify_that!(nodes, elements_are![eq(r#""urn:ngsi-ld:V:1""#)])
    }

    #[gtest]
    fn a_filter_on_a_number_member_compares_by_value() -> Result<()> {
        let nodes = selected("$.data[0].speed[?(@.value == 2.5)].datasetId", ENTITIES)?;
        verify_that!(nodes, elements_are![eq(r#""urn:ngsi-ld:Dataset:ns-2""#)])
    }

    #[gtest]
    fn a_filter_with_two_conditions_needs_both() -> Result<()> {
        let nodes = selected("$.data[0].speed[?(@.datasetId == 'urn:ngsi-ld:Dataset:ns-1' && @.value == 1)].value", ENTITIES)?;
        verify_that!(nodes, elements_are![eq("1")])?;
        let none = selected("$.data[0].speed[?(@.datasetId == 'urn:ngsi-ld:Dataset:ns-1' && @.value == 2)].value", ENTITIES)?;
        verify_that!(none, is_empty())
    }

    #[gtest]
    fn the_length_function_counts_the_items_of_an_array_and_the_members_of_an_object() -> Result<()> {
        let two_instances = selected("$.data[?length(@.speed) == 2].id", ENTITIES)?;
        verify_that!(two_instances, elements_are![eq(r#""urn:ngsi-ld:V:1""#)])?;
        let one_member = selected("$.data[?length(@.speed) == 1].id", ENTITIES)?;
        verify_that!(one_member, elements_are![eq(r#""urn:ngsi-ld:V:2""#)])
    }

    #[gtest]
    fn the_count_function_counts_the_nodes_of_an_absolute_query() -> Result<()> {
        let items = r#"[{"a":1,"b":2},{"c":3}]"#;
        verify_that!(selected("$[?count($[1].*)==1]", items)?, len(eq(2)))?;
        verify_that!(selected("$[?count($[0].*)==2]", items)?, len(eq(2)))?;
        verify_that!(selected("$[?count($[0].*)==1]", items)?, is_empty())
    }

    #[gtest]
    fn a_wildcard_selects_every_member_or_item() -> Result<()> {
        verify_that!(selected("$.data[0].speed[*].value", ENTITIES)?, elements_are![eq("1"), eq("2.5")])?;
        verify_that!(selected("$.data[0].name.*", ENTITIES)?, elements_are![eq(r#""Property""#), eq(r#""a""#)])
    }

    #[gtest]
    fn a_descendant_segment_finds_a_member_at_any_depth() -> Result<()> {
        let nodes = selected("$..datasetId", ENTITIES)?;
        verify_that!(nodes, elements_are![eq(r#""urn:ngsi-ld:Dataset:ns-1""#), eq(r#""urn:ngsi-ld:Dataset:ns-2""#)])?;
        let base = selected("$..['@base']", r#"{"@context":[{"@base":"https://example.org/"}],"id":"x"}"#)?;
        verify_that!(base, elements_are![eq(r#""https://example.org/""#)])
    }

    #[gtest]
    fn a_quoted_member_name_selects_a_name_a_dot_cannot_write() -> Result<()> {
        let nodes = selected("$['@context'][0]", ENTITIES)?;
        verify_that!(nodes, elements_are![eq(r#""https://example.org/c""#)])?;
        let dataset = selected(
            "$.dataset['urn:ngsi-ld:Dataset:ns-secondary'].value",
            r#"{"dataset":{"urn:ngsi-ld:Dataset:ns-secondary":{"value":7},"@none":{"value":1}}}"#,
        )?;
        verify_that!(dataset, elements_are![eq("7")])
    }

    #[gtest]
    fn an_item_filter_selects_from_an_array_of_scalars_and_of_pairs() -> Result<()> {
        let values = r#"{"values":[[10,"2020-08-01T12:00:00Z"],[20,"2020-08-01T12:05:00Z"]]}"#;
        let nodes = selected("$.values[?(@[0] == 20 && @[1] == '2020-08-01T12:05:00Z')]", values)?;
        verify_that!(nodes, elements_are![eq(r#"[20,"2020-08-01T12:05:00Z"]"#)])?;
        let objects = selected(
            "$.object[?(@ == 'urn:ngsi-ld:Partner:ns-2')]",
            r#"{"object":["urn:ngsi-ld:Partner:ns-1","urn:ngsi-ld:Partner:ns-2"]}"#,
        )?;
        verify_that!(objects, elements_are![eq(r#""urn:ngsi-ld:Partner:ns-2""#)])
    }

    #[gtest]
    fn numbers_spelled_differently_are_different_nodes_but_compare_equal_in_a_filter() -> Result<()> {
        verify_that!(document("1")?, not(eq(&document("1.0")?)))?;
        let nodes = selected("$.items[?(@.v == 1)].v", r#"{"items":[{"v":1.0},{"v":1},{"v":2}]}"#)?;
        verify_that!(nodes, len(eq(2)))
    }

    #[gtest]
    fn a_member_order_is_kept_in_the_selection() -> Result<()> {
        verify_that!(selected("$.*", r#"{"z":1,"a":2,"m":3}"#)?, elements_are![eq("1"), eq("2"), eq("3")])
    }
}
