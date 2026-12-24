//! The probe of a hop over a temporal window: the history instances of the
//! Relationship inside it, and the Temporal Evolutions of the entities they
//! name.
//!
//! Most instances of a Relationship name an entity another one names. Read for
//! each of them, the history of that entity would cost the product of the two, so
//! it is read once for all of them.
//!
//! A filter that selects Entities asks a hop once for each, and stops at the
//! first instance that names an entity meeting the rest of the term. PostgreSQL
//! keeps what it found for an entity in a `Memoize` node, for the instances after
//! and for the Entities the filter is asked of after
//! ([`LinkedHop::objects_in_turn`]).
//!
//! The filter a representation tests its instances with (clause 5.7.4.4, last
//! step) asks the hop of every instance of the Relationship. There the entities
//! the instances name are gathered first, each once, the ones that meet the rest
//! of the term are kept, and an instance is looked up among those. A further hop
//! is asked of every entity gathered, and gathers what all of them name in the
//! same way.

use crate::{
    history_source::{HistoryOf, PendingEntries},
    one_time_gate::among,
    q_predicate::{
        history_aliases::HistoryAliases,
        history_window::HistoryWindow,
        resolved_filter::HopGuard,
        traversal::{GuardedRow, LinkedHop, ObjectColumn, object_alias, relationship_kinds},
    },
};
use andromeda_postgresql_schema::{current::Entities, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::{boolean_test::boolean_test, catalog_function::generate_series, literal::int_literal, scalar_subquery::scalar_subquery};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Asterisk, Condition, Expr as SeaExpr, ExprTrait, JoinType, Query, SelectStatement, SimpleExpr, TableRef};

impl LinkedHop {
    /// The Relationship's instances inside `window` that name an entity the type
    /// guard and `inner` keep.
    pub(super) fn windowed_probe(&self, relationship_id: AttributeNameKey, guard: &HopGuard<'_>, window: &HistoryWindow, inner: Condition) -> SelectStatement {
        if let Some(named) = self.every_entity_named(relationship_id, window) {
            let mut probe = self.windowed_objects(relationship_id, window);
            probe.and_where(among(self.object(), self.entities_met(named, guard, window, inner)));
            return probe;
        }
        self.entity_in_turn(self.objects_in_turn(relationship_id, window), guard, window, tested_on_the_entity(inner))
    }

    /// `probe`, a select of the objects of a Relationship, joined to the entity
    /// each one names that the type guard and `inner` keep.
    ///
    /// PostgreSQL keeps the entities of this join by the object that names them
    /// (see [`Self::objects_in_turn`]), and `inner` is part of what it keeps. Over
    /// recorded rows the entity is joined by its `id`, which is unique, so one that
    /// passes is kept with the first row found. Queued entries beside them make the
    /// entities a union, which a join reads whole, so there each object looks up
    /// its entity in a subquery of its own. That one is kept only where it fails,
    /// since the probe stops at an entity that passes.
    fn entity_in_turn(&self, mut probe: SelectStatement, guard: &HopGuard<'_>, window: &HistoryWindow, inner: Condition) -> SelectStatement {
        let entities = window.evolutions(self.linked());
        match window.queue_beside_linked() {
            PendingEntries::Absent => {
                self.join_linked_entities(&mut probe, entities);
                self.completed(probe, guard, GuardedRow::Catalogue, inner)
            }
            PendingEntries::Unioned => {
                let entity = self.completed(self.entity_named(entities), guard, GuardedRow::Catalogue, inner);
                probe.join_lateral(JoinType::Join, entity, self.linked(), SimpleExpr::from(true)).take()
            }
        }
    }

    /// The entity of `entities` an object names, looked up by itself for each
    /// object the select is joined to.
    fn entity_named(&self, entities: TableRef) -> SelectStatement {
        Query::select()
            .column((self.linked(), Asterisk))
            .from(entities)
            .and_where(self.is_named())
            .offset(0)
            .take()
    }

    /// The Relationship's instances inside the window, each beside every object
    /// it holds, for a probe that tests the entity of one object after another
    /// and stops at the first that passes.
    ///
    /// PostgreSQL keeps the outcome of a test for the next object naming the same
    /// entity only where it expects more objects than entities. It takes the
    /// objects of an instance, which a function returns, for 100 rows of as many
    /// entities, so it has to expect several instances, and it expects one where
    /// the history has no statistics yet. The series joined to the instances holds
    /// one row and multiplies nothing, but its bound is a subquery, and such a
    /// series counts as 1000 rows. The instances are a subquery of their own
    /// (`OFFSET 0`), planned to be read whole: the count would otherwise promise a
    /// match so early that reading a table from its start looked cheapest.
    fn objects_in_turn(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> SelectStatement {
        let aliases = HistoryAliases::at_depth(self.depth);
        let one = || int_literal(1);
        let instances = window
            .probe_of(relationship_id, &aliases)
            .clear_selects()
            .expr(aliases.instance_column(AttributeHistory::ValueObject))
            .expr(aliases.instance_column(AttributeHistory::ValueUri))
            .join(
                JoinType::Join,
                TableRef::FunctionCall(
                    generate_series(one(), scalar_subquery(Query::select().expr(one()).take())),
                    Alias::new("one").into(),
                ),
                Condition::all(),
            )
            .and_where(holds_objects(&aliases))
            .offset(0)
            .take();
        let mut probe = Query::select();
        probe.expr(one()).from_subquery(instances, aliases.instance());
        self.join_instance_objects(&mut probe, &aliases);
        probe
    }

    /// The Relationship's instances inside the window, each beside every object
    /// it holds, correlated against the window's temporal entity.
    ///
    /// History keeps a Relationship's objects as current state does, a single
    /// one in `value_uri` and several in `value_object`, so each instance
    /// expands the same way.
    fn windowed_objects(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> SelectStatement {
        let aliases = HistoryAliases::at_depth(self.depth);
        let mut probe = window.probe_of(relationship_id, &aliases);
        self.join_instance_objects(&mut probe, &aliases);
        probe.and_where(holds_objects(&aliases));
        probe
    }

    /// Join to `probe` one row per object the history instance under `aliases`
    /// holds.
    fn join_instance_objects(&self, probe: &mut SelectStatement, aliases: &HistoryAliases) {
        self.join_objects(
            probe,
            aliases.instance_column(AttributeHistory::ValueObject),
            aliases.instance_column(AttributeHistory::ValueUri),
        );
    }

    /// The window over the Temporal Evolution the hop through the Relationship
    /// keyed `relationship_id` from `window` lands on.
    pub(crate) fn landed_on(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> HistoryWindow {
        window
            .over(HistoryOf::Entity(SeaExpr::col((self.linked(), Entities::Id))))
            .of_each(self.every_entity_named(relationship_id, window))
    }

    /// The identifier of every entity the hop from `window` lands on, each once,
    /// where the probe of the hop is asked of many instances in turn: of each
    /// one `window` reduces the Relationship to, or of each entity an earlier hop
    /// landed on. `None` where it is asked once.
    ///
    /// The select names none of the instances the probe is asked of, so
    /// PostgreSQL reads it once, and what the entities hold is read once however
    /// many instances name them.
    fn every_entity_named(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> Option<SelectStatement> {
        if let Some(whole) = window.unreduced(relationship_id) {
            let mut named = self.objects_named(relationship_id, &whole);
            return Some(named.distinct().take());
        }
        let entities = window.entities()?;
        let earlier = Alias::new(object_alias(self.depth.checked_sub(1)?));
        let each = window.over(HistoryOf::Entity(SeaExpr::col((earlier.clone(), ObjectColumn))));
        let named = self.objects_named(relationship_id, &each).offset(0).take();
        let mut every = Query::select();
        every
            .distinct()
            .expr(self.object())
            .from_subquery(entities.clone(), earlier) // clone: the earlier hop reads the same entities
            .join_lateral(JoinType::Join, named, Alias::new(self.objects.as_str()), SimpleExpr::from(true));
        Some(every)
    }

    /// The entities of `named`, a select of identifiers under this hop's object
    /// alias, that the type guard and `inner` keep.
    ///
    /// They are looked up one by one and `inner` is tested on each, so what is
    /// read is their history alone, whatever else the branch holds. PostgreSQL
    /// would choose among orders by the statistics of the branch, and one that is
    /// being staged has none.
    fn entities_met(&self, named: SelectStatement, guard: &HopGuard<'_>, window: &HistoryWindow, inner: Condition) -> SelectStatement {
        let entity = self.entity_named(window.evolutions(self.linked()));
        let mut met = Query::select();
        met.column((self.linked(), Entities::Id))
            .from_subquery(named, Alias::new(self.objects.as_str()))
            .join_lateral(JoinType::Join, entity, self.linked(), SimpleExpr::from(true));
        self.completed(met, guard, GuardedRow::Catalogue, tested_on_the_entity(inner))
    }

    /// The objects the Relationship's instances inside `window` hold.
    fn objects_named(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> SelectStatement {
        self.windowed_objects(relationship_id, window).clear_selects().expr(self.object()).take()
    }
}

/// Whether the history instance under `aliases` is one of a Relationship, whose
/// value is the objects it holds.
fn holds_objects(aliases: &HistoryAliases) -> SimpleExpr {
    SeaExpr::expr(aliases.instance_column(AttributeHistory::AttributeKind)).is_in(relationship_kinds())
}

/// `inner`, tested on each linked entity as it is read and never turned into a
/// join, so its outcome belongs to the entity.
fn tested_on_the_entity(inner: Condition) -> Condition {
    if inner.is_empty() {
        inner
    } else {
        Condition::all().add(boolean_test(SimpleExpr::from(inner)))
    }
}
