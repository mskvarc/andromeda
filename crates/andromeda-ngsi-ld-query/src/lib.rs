//! The NGSI-LD query languages: their grammars, their ASTs and their compiled forms.
//!
//! ETSI GS CIM 009 v1.9.1 defines a family of query facilities, namely `q` (clause
//! 4.9), `georel` (4.10), `scopeQ` (4.19), type selection (4.17), `orderBy`
//! (4.23), projection (4.21) and the temporal window (4.5.19), that a broker
//! must read identically wherever they appear. This crate owns all of them: each
//! concept's grammar, its AST and its compiled model live in one directory, so
//! a change to one concept touches one directory rather than several pipeline
//! stages.
//!
//! Modules are therefore named after NGSI-LD concepts, never after stages. How
//! a compiled query is rendered as SQL is deliberately absent: that is a
//! property of a backend. Nothing here names a database.
//!
//! Evaluating a query against an entity held in memory is absent for the same
//! reason: it is an execution of the languages, not part of them.
//!
//! Term expansion is likewise inverted rather than depended upon: compilation
//! that needs a term expanded against an `@context` asks a
//! [`term_expander::TermExpander`], and a stored filter read back in a
//! reader's terms asks a [`term_compactor::TermCompactor`]; the JSON-LD engine
//! implements both.
//!
//! The names a language carries have two stages, [`name_stage::Written`] (as the
//! client wrote them) and [`name_stage::Expanded`] (absolute IRIs through the
//! request `@context`). A tree that exists in both is generic over the stage:
//! [`filter::Filter`], [`type_selection::TypeSelection`],
//! [`entity_constraint::EntityConstraint`], [`geo::geo_constraint::GeoConstraint`]
//! and the `aggrGroupBy` trees. Expansion and compaction are the free functions
//! that cross between the stages, and a stored text is checked into the expanded
//! stage by `into_expanded`. An execution reads only the expanded stage, so the
//! compiler refuses to run a tree whose terms have not been expanded.

pub mod candidate_filters;
pub mod comma_separated_list;
pub mod count_policy;
pub mod csr;
pub mod cursor;
pub mod dataset_selector;
pub mod defined_token;
pub mod entity;
pub mod entity_constraint;
pub mod entity_constraint_expansion;
pub mod entity_filters;
pub mod entity_selection;
pub mod filter;
pub mod geo;
pub mod identifier_axis;
pub mod name_stage;
#[cfg(any(test, feature = "test-support"))]
pub mod namespace_expander;
pub mod ordering;
pub mod page_reach;
pub mod page_window;
#[cfg(test)]
mod parse_behaviour_tests;
pub mod pattern;
pub mod projection;
pub mod query_error;
pub mod query_flag;
pub mod query_identity;
mod query_text;
pub mod read_order;
mod request_coordinates;
pub mod scope;
pub mod source_merge;
pub mod split_filter;
pub mod standing_instant;
pub mod temporal;
pub mod term_compactor;
pub mod term_expander;
pub mod type_selection;

#[cfg(test)]
andromeda_architecture_checks::dependency_boundary! {
    allow_workspace_dependencies: [
        "andromeda-json-literal",
        "andromeda-ngsi-ld-geometry",
        "andromeda-ngsi-ld-lexicon",
        "andromeda-ngsi-ld-number",
        "andromeda-ngsi-ld-representation",
        "andromeda-ngsi-ld-value-order",
        "andromeda-ngsi-ld-vocabulary",
    ],
    allow_workspace_dev_dependencies: [
    ],
    allow_production_dependencies: [],
}

#[cfg(test)]
andromeda_architecture_checks::forbid_sql!();

#[cfg(test)]
mod query_identity_golden_tests;
