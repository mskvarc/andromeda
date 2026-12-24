//! The probe of a hop over a temporal window: the history instances of the
//! Relationship inside it, and the Temporal Evolutions of the entities they
//! name.
//!
//! A filter that selects Entities asks a hop once for each, and stops at the
//! first instance that names an entity meeting the rest of the term. The filter
//! a representation tests its instances with (clause 5.7.4.4, last step) asks it
//! of every instance of the Relationship, most of which name an entity another
//! one names. Read for each of them, the history of that entity would cost the
//! product of the two. So the entities the instances name are gathered first,
//! each once, the ones that meet the rest of the term are kept, and an instance
//! is looked up among those. A further hop is asked of every entity gathered,
//! and gathers what all of them name in the same way.

use crate::{
    history_source::HistoryOf,
    one_time_gate::among,
    q_predicate::{
        history_aliases::HistoryAliases,
        history_window::HistoryWindow,
        resolved_filter::HopGuard,
        traversal::{GuardedRow, LinkedHop, ObjectColumn, object_alias, relationship_kinds},
    },
};
use andromeda_postgresql_schema::{current::Entities, temporal::AttributeHistory};
use andromeda_postgresql_seaquery::boolean_test::boolean_test;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Asterisk, Condition, Expr as SeaExpr, ExprTrait, JoinType, Query, SelectStatement, SimpleExpr};

impl LinkedHop {
    /// The Relationship's instances inside `window` that name an entity the type
    /// guard and `inner` keep.
    pub(super) fn windowed_probe(&self, relationship_id: AttributeNameKey, guard: &HopGuard, window: &HistoryWindow, inner: Condition) -> SelectStatement {
        let mut probe = self.windowed_objects(relationship_id, window);
        if let Some(named) = self.every_entity_named(relationship_id, window) {
            probe.and_where(among(self.object(), self.entities_met(named, guard, window, inner)));
            return probe;
        }
        self.join_linked_entities(&mut probe, window.evolutions(self.linked()));
        self.completed(probe, guard, GuardedRow::Catalogue, inner)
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
        self.join_objects(
            &mut probe,
            aliases.instance_column(AttributeHistory::ValueObject),
            aliases.instance_column(AttributeHistory::ValueUri),
        );
        probe.and_where(SeaExpr::expr(aliases.instance_column(AttributeHistory::AttributeKind)).is_in(relationship_kinds()));
        probe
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
    fn entities_met(&self, named: SelectStatement, guard: &HopGuard, window: &HistoryWindow, inner: Condition) -> SelectStatement {
        let entity = Query::select()
            .column((self.linked(), Asterisk))
            .from(window.evolutions(self.linked()))
            .and_where(self.is_named())
            .offset(0)
            .take();
        let mut met = Query::select();
        met.column((self.linked(), Entities::Id))
            .from_subquery(named, Alias::new(self.objects.as_str()))
            .join_lateral(JoinType::Join, entity, self.linked(), SimpleExpr::from(true));
        let inner = if inner.is_empty() {
            inner
        } else {
            Condition::all().add(boolean_test(SimpleExpr::from(inner)))
        };
        self.completed(met, guard, GuardedRow::Catalogue, inner)
    }

    /// The objects the Relationship's instances inside `window` hold.
    fn objects_named(&self, relationship_id: AttributeNameKey, window: &HistoryWindow) -> SelectStatement {
        self.windowed_objects(relationship_id, window).clear_selects().expr(self.object()).take()
    }
}
