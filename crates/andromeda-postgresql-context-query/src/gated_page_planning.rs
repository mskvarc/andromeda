//! How PostgreSQL may plan a gated page, which the reads its selection holds
//! decide.
//!
//! A gated page keeps one generic plan per connection when every read it
//! makes takes one access path whatever the request binds. The selection's
//! types, the key of an Attribute the walks read in value order and every
//! limit are literals, the walks probe each Entity by its key behind fences
//! the planner cannot flatten, each gate is a one-time filter decided when the
//! statement runs, and each count and read of a keyed conjunct goes through
//! the B-tree over the columns it compares. A `q` of one Linked Entity hop
//! alone, read as the page's keyed conjunct, keeps it too when its inner term is read through
//! such a B-tree on the linked entities: the walks test the inner term on each
//! linked entity by its key, and the inward read starts at that B-tree. A
//! geo-query beside them changes nothing: its box hits are read through the
//! spatial index under a bound written into the statement and each Entity is
//! probed for it by its key. Planned with its values, the page of one trip
//! among 719 663 stop times spends 1.5 ms planning on every request and
//! executes on the same plan in 0.3 ms, and the page of the 175 025 stop
//! times on trips with one of five headsigns spends 3.6 ms planning and
//! executes in 0.7 ms, or 0.6 ms on the generic plan.
//!
//! Three reads change with their values, and a page holding one is planned
//! with them:
//!
//! - a literal pattern is read as a B-tree range over its anchored prefix or
//!   through the trigrams it holds, where a parameter reads every value of the
//!   attribute: among the trips `direction==0;headSign~="^Vaj.*"` takes 10 ms
//!   planned with its values and 21 ms without them. A sub-Attribute equality
//!   and an existence, read through a GIN as a pattern is, are planned with
//!   their values as well, and so is a hop whose inner term is one of them:
//!   `hasTrip{headSign}~="^Vaj.*"` executes in 35 ms planned without its
//!   values and in 24 ms with them;
//! - a literal `scopeQ` lets a probe reject an Entity through the scope index;
//! - a Linked Entity hop beside any other term of `q`, in a disjunction or
//!   behind a complement included: `hasTrip{headSign}=="Vajnory";stopSequence>30`
//!   executes in 44.4 ms planned without its values and in 38.4 ms with them.
//!
//! So is a page whose `q` passes over linked entities
//! ([`passed_over_planning`]).
//!
//! The planning decides how the page reads a geo-query's reference geometry
//! (`ReferenceReading::under`): once per execution under a generic plan, spelled
//! into every test under a plan made with the values.

use crate::passed_over_planning::passed_over_planning;
use andromeda_ngsi_ld_query::entity_selection::EntitySelection;
use andromeda_postgresql_query::q_predicate::keyed_term::{AccessPath, CandidateRead, KeyedCandidates};
use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;

/// How PostgreSQL may plan the gated page of `selection` whose keyed `q`
/// conjuncts are `terms`, none for a geo page whose `q` has none.
///
/// One generic plan per connection serves it when every term takes one access
/// path whatever is bound, `selection` has no `scopeQ`, and `q` crosses no
/// Linked Entity or is one hop alone, read as the one term in `terms`, that
/// passes over none. The page is planned with its values otherwise.
pub(crate) fn gated_page_planning(selection: &EntitySelection, terms: &[KeyedCandidates<'_>]) -> StatementPlanning {
    let fixed_paths = terms.iter().all(|keyed| keyed.access == AccessPath::Fixed);
    let scoped = selection.scope_q.is_some();
    let terms_of_q = selection.q.as_ref().map_or_else(Vec::new, |q| q.filter().terms());
    let hopped = terms_of_q.iter().any(|term| term.path().is_linked());
    let lone_keyed_hop = matches!((terms_of_q.as_slice(), terms), ([_], [keyed]) if keyed.read == CandidateRead::Linked);
    let planning = if fixed_paths && !scoped && (!hopped || lone_keyed_hop) {
        StatementPlanning::GenericSerial
    } else {
        StatementPlanning::GatedBranches
    };
    passed_over_planning(planning, selection)
}
