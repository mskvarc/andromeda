//! How PostgreSQL may plan a gated page, which the reads its selection holds
//! decide.
//!
//! A gated page keeps one generic plan per connection when every read it
//! makes takes one access path whatever the request binds. The selection's
//! types, the key of an Attribute the walks read in value order and every
//! limit are literals, the walks probe each Entity by its key behind fences
//! the planner cannot flatten, each gate is a one-time filter decided when the
//! statement runs, and each count and read of a keyed conjunct goes through
//! the B-tree over the columns it compares. A geo-query beside them changes
//! nothing: its box hits are read through the spatial index under a bound
//! written into the statement and each Entity is probed for it by its key.
//! Planned with its values, the page of one trip among 719 663 stop times
//! spends 1.5 ms planning on every request and executes on the same plan in
//! 0.3 ms.
//!
//! Three reads change with their values, and a page holding one is planned
//! with them:
//!
//! - a literal pattern is read as a B-tree range over its anchored prefix or
//!   through the trigrams it holds, where a parameter reads every value of the
//!   attribute: among the trips `direction==0;headSign~="^Vaj.*"` takes 10 ms
//!   planned with its values and 21 ms without them. A sub-Attribute equality
//!   and an existence, read through a GIN as a pattern is, are planned with
//!   their values as well;
//! - a literal `scopeQ` lets a probe reject an Entity through the scope index;
//! - a Linked Entity hop anywhere in `q`, a disjunction's included, since a
//!   hop's inner term is read on the linked entities as the term itself is
//!   read, a pattern through its literal: `hasTrip{headSign}~="^Vaj.*"`
//!   executes in 35 ms planned without its values and in 24 ms with them. The
//!   walks test the inner term on each linked entity by its key, whatever
//!   is bound.
//!
//! The planning decides how the page reads a geo-query's reference geometry
//! (`ReferenceReading::under`): once per execution under a generic plan, spelled
//! into every test under a plan made with the values.

use andromeda_ngsi_ld_query::entity_selection::EntitySelection;
use andromeda_postgresql_query::q_predicate::keyed_term::KeyedCandidates;
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;

/// How PostgreSQL may plan the gated page of `selection` whose keyed `q`
/// conjuncts are `terms`, none for a geo page whose `q` has none.
///
/// One generic plan per connection serves it when every term is read through
/// a B-tree, `selection` has no `scopeQ` and `q` crosses no Linked Entity.
/// The page is planned with its values otherwise.
pub(crate) fn gated_page_planning(selection: &EntitySelection, terms: &[KeyedCandidates<'_>]) -> StatementPlanning {
    let b_tree_reads = terms.iter().all(|keyed| keyed.entries.is_some());
    let scoped = selection.scope_q.is_some();
    let hopped = selection.q.as_ref().is_some_and(|q| q.filter().contains_linked_hop());
    if b_tree_reads && !scoped && !hopped {
        StatementPlanning::GenericSerial
    } else {
        StatementPlanning::GatedBranches
    }
}
