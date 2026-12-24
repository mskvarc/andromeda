//! What the Relationships of a hop name, read over a set of entities rather
//! than once for each.
//!
//! A probe asks one Entity whether its hop lands on an entity that meets a
//! test. Listing what a hop names starts from every entity holding the
//! Relationship instead, and goes on from the entities it names.

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::traversal::{LinkedHop, relationship_kinds},
    standing_instant::instant_of,
};
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities};
use andromeda_postgresql_seaquery::literal::int_literal;
use andromeda_postgresql_stored_form::{entity_sides::holds_standing_state, expiry::unexpired};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use sea_query::{Alias, Expr as SeaExpr, ExprTrait, Func, Query, SelectStatement, SimpleExpr};

/// The objects the instances of one Relationship name, one row each.
pub(crate) struct NamedObjects {
    /// The select, returning nothing yet.
    pub(crate) select: SelectStatement,
    /// The object of a row.
    pub(crate) object: SimpleExpr,
}

impl LinkedHop {
    /// The alias the hop reads the Relationship's instances under.
    pub(crate) fn instances(&self) -> Alias {
        Alias::new(self.attributes.as_str())
    }

    /// The objects the Relationship's standing instances name on the entities
    /// whose keys `holders` yields, in the branch and at the instant of
    /// `outer`, one row each, for the caller to say what is returned of them.
    pub(crate) fn named_objects(&self, relationship_id: AttributeNameKey, outer: &EntityRowRefs, holders: SelectStatement) -> NamedObjects {
        let hop = || self.instances();
        let single: SimpleExpr = Func::coalesce([
            SeaExpr::col((hop(), CurrentAttributes::ValueUri)),
            SeaExpr::col((hop(), CurrentAttributes::ValueLongUri)),
        ])
        .into();
        let mut select = Query::select();
        select.from(outer.table(CurrentAttributes::Table).alias(hop()));
        self.join_objects(&mut select, SeaExpr::col((hop(), CurrentAttributes::ValueObject)), single);
        select
            .and_where(SeaExpr::col((hop(), CurrentAttributes::AttributeNameKey)).eq(relationship_id.get()))
            .and_where(SeaExpr::col((hop(), CurrentAttributes::AttributeKind)).is_in(relationship_kinds()))
            .and_where(unexpired(SeaExpr::col((hop(), CurrentAttributes::ExpiresAt)), instant_of(outer.standing())))
            .and_where(SeaExpr::col((hop(), CurrentAttributes::EntityKey)).in_subquery(holders));
        NamedObjects { select, object: self.object() }
    }

    /// `SELECT "entity_key"` of the standing entities `named` names.
    pub(crate) fn entities_named(&self, named: NamedObjects, outer: &EntityRowRefs) -> SelectStatement {
        let NamedObjects { mut select, object } = named;
        select.expr(object);
        let mut entities = Query::select();
        entities
            .column((self.linked(), Entities::EntityKey))
            .from(outer.table(Entities::Table).alias(self.linked()))
            .and_where(holds_standing_state(self.linked(), instant_of(outer.standing())))
            .and_where(SeaExpr::col((self.linked(), Entities::Id)).in_subquery(select));
        entities
    }

    /// `SELECT 1` of the standing entity `object` names, for an `EXISTS`.
    pub(crate) fn standing_entity(&self, object: SimpleExpr, outer: &EntityRowRefs) -> SelectStatement {
        let mut entity = Query::select();
        entity
            .expr(int_literal(1))
            .from(outer.table(Entities::Table).alias(self.linked()))
            .and_where(SeaExpr::col((self.linked(), Entities::Id)).eq(object))
            .and_where(holds_standing_state(self.linked(), instant_of(outer.standing())));
        entity
    }
}
