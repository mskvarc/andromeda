//! The clause 4.9 linked-entity traversal axis compiled to a correlated probe.
//!
//! `rel{attr}=="x"` asks about an attribute of the entity a Relationship points
//! at, so answering it means leaving the row being filtered. One hop becomes one
//! `EXISTS`: the Relationship's instances are read, each object they hold is
//! expanded to one row and joined to the entity it names, and the rest of the
//! predicate is compiled against that entity. Hops nest, so the probes nest
//! with them.
//!
//! Over current state the instances are `current_attributes` rows and the join
//! lands on `entities.id`, because a Relationship's object is the Entity's URI
//! (clause 4.5.3); it is the surrogate `entity_key` of that row the inner
//! predicate correlates against, and the linked entity's `entity_search` row is
//! joined only when the hop carries a type guard, the one thing a hop reads
//! from it. Over a temporal window the instances are the history instances
//! inside it, and the join lands on the linked entity's Temporal
//! Evolution in the temporal catalogue, whose types a guard reads: the
//! `temporal_linked_retrieval` extension renders every Linked Entity over the
//! window of the roots, so a hop asks about the instances of the linked entity
//! inside that window too.
//!
//! An index path reads the same hop inward instead, from the linked entities
//! the rest of the predicate keeps to the instances naming them
//! ([`LinkedHop::linking_branches`]), so its cost follows the linked matches
//! rather than the Entities being filtered.
//!
//! A hop over a window reads long histories on both sides, so what it reads of a
//! linked entity is read once however many instances name it (see
//! [`windowed_hop`]).
//!
//! This lives apart from the comparison rendering next door because it changes
//! *which row* is being asked about rather than *what is asked* of it; the two
//! change for unrelated reasons.

/// What the Relationships of a hop name, over a set of entities.
pub(crate) mod named_objects;
/// The probe of a hop over a temporal window.
mod windowed_hop;

use crate::{
    entity_row_refs::EntityRowRefs,
    q_predicate::{
        instance_scan::InstanceScan,
        resolved_filter::{HopGuard, TypeGuard},
    },
    standing_instant::instant_of,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_query::filter::reading::family_reading::hop_families;
use andromeda_postgresql_schema::current::{CurrentAttributes, Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    jsonb::{jsonb_array_elements_text, jsonb_build_array},
    literal::int_literal,
    operator::array_contains_key,
    pg_array::is_none_of,
    pg_operator::PgBinaryOperator,
};
use andromeda_postgresql_stored_form::{entity_sides::holds_standing_state, expiry::unexpired};
use andromeda_postgresql_stored_values::{
    attribute_kind_code::stored_attribute_kind,
    attribute_name_key::AttributeNameKey,
    entity_type_name_key::EntityTypeNameKey,
};
use sea_query::{Alias, Condition, Expr as SeaExpr, ExprTrait, Func, Iden, JoinType, Query, SelectStatement, SimpleExpr, TableRef};

/// One hop of a traversal: the relations its probe introduces, and the probe
/// itself.
///
/// The aliases are suffixed by the hop's depth so a nested traversal's probe
/// cannot shadow the one enclosing it, and they are decided once here rather
/// than by the caller, because the caller needs the *same* aliases twice: once
/// to compile the inner predicate against the entity this hop lands on, and
/// again to render the probe around it.
pub(crate) struct LinkedHop {
    /// How many hops into the traversal this one is, counting from one.
    depth: usize,
    /// Alias of this hop's `current_attributes` scan.
    attributes: String,
    /// Alias of the objects this hop's instances hold, one row each.
    objects: String,
    /// Alias of the `entities` row this hop lands on.
    linked_entity: String,
    /// Alias of that entity's `entity_search` row, joined only for a type guard.
    linked_search: String,
}

impl LinkedHop {
    /// The hop `depth` levels into a traversal, counting from one.
    pub(crate) fn at_depth(depth: usize) -> LinkedHop {
        LinkedHop {
            depth,
            attributes: format!("ca_ln{depth}"),
            objects: object_alias(depth),
            linked_entity: format!("le{depth}"),
            linked_search: format!("ls{depth}"),
        }
    }

    /// Where a predicate compiled *inside* this hop reads its entity: the
    /// linked identity and search rows, whose key its probes correlate on.
    ///
    /// The linked entity is read in the branch of the statement this hop is
    /// nested in, `outer`, rather than in the live default schema, and judged
    /// standing at the instant `outer` stands at.
    pub(crate) fn inner_rows(&self, outer: &EntityRowRefs) -> EntityRowRefs {
        EntityRowRefs::aliased(
            outer.schema().cloned(),
            Alias::new(self.linked_entity.as_str()),
            Alias::new(self.linked_search.as_str()),
        )
        .standing_at(outer.standing())
    }

    /// Wrap an already-compiled inner predicate in this hop's probe.
    ///
    /// The probe is an `EXISTS` over the Relationship's instances `outer`
    /// reads, joined to the entity each one names. Over current state those are
    /// the `current_attributes` rows of the outer entity; over a temporal
    /// window they are the history instances inside it, so a temporal `q`
    /// follows the targets the Relationship named inside the window (clause
    /// 5.7.4.4), and the window's probe becomes one `EXISTS`. The join
    /// lands on the Entity's `id`, the unique external key of `entities`, and
    /// keeps the linked Entity's side the outer read serves.
    ///
    /// A deleted Relationship needs no exclusion: `current_attributes` holds no
    /// tombstone row, and the history probe excludes deletions itself.
    pub(crate) fn probe(&self, relationship_id: AttributeNameKey, guard: &HopGuard<'_>, outer: &InstanceScan<'_>, inner: Condition) -> Condition {
        match outer {
            InstanceScan::Current(rows) | InstanceScan::Walked(rows) => {
                let probe = self.current_objects(relationship_id, rows);
                Condition::all().add(SeaExpr::exists(self.completed(probe, guard, GuardedRow::Search(rows), inner)))
            }
            InstanceScan::History(window) => Condition::all().add(SeaExpr::exists(self.windowed_probe(relationship_id, guard, window, inner))),
        }
    }

    /// The alias of the entity the hop lands on.
    fn linked(&self) -> Alias {
        Alias::new(self.linked_entity.as_str())
    }

    /// An object one of the instances holds.
    fn object(&self) -> SimpleExpr {
        SeaExpr::col((Alias::new(self.objects.as_str()), ObjectColumn))
    }

    /// The hop read inward, in the branch `outer` names: two selects of the
    /// `entity_key` of every Entity whose standing instance of the
    /// Relationship names an entity the type guard and `inner` keep.
    ///
    /// Each starts at the linked entities and reaches the instances naming
    /// them through an index over the object: a single object through
    /// `idx_ca_value_uri`, several through the containment
    /// `idx_ca_value_object` answers, since an array of objects holds plain
    /// URIs. A `value_long_uri` object is longer than any Entity identifier,
    /// so it names no stored entity and needs no select. An Entity appears
    /// once for each instance and object that reaches a kept entity.
    pub(crate) fn linking_branches(
        &self,
        relationship_id: AttributeNameKey,
        guard: &HopGuard<'_>,
        outer: &EntityRowRefs,
        inner: Condition,
    ) -> [SelectStatement; 2] {
        let hop = || Alias::new(self.attributes.as_str());
        let linked_id = || SeaExpr::col((Alias::new(self.linked_entity.as_str()), Entities::Id));
        let single = SeaExpr::col((hop(), CurrentAttributes::ValueUri)).equals((Alias::new(self.linked_entity.as_str()), Entities::Id));
        let several = SimpleExpr::from(SeaExpr::col((hop(), CurrentAttributes::ValueObject))).array_contains(jsonb_build_array(linked_id()));
        // clone: both selects test the linked entity
        [
            self.linking_branch(relationship_id, guard, outer, inner.clone(), single),
            self.linking_branch(relationship_id, guard, outer, inner, several),
        ]
    }

    /// One select of [`Self::linking_branches`]: the Relationship's standing
    /// instances `names_linked` joins to the linked entity.
    fn linking_branch(
        &self,
        relationship_id: AttributeNameKey,
        guard: &HopGuard<'_>,
        outer: &EntityRowRefs,
        inner: Condition,
        names_linked: SimpleExpr,
    ) -> SelectStatement {
        let hop = || Alias::new(self.attributes.as_str());
        let mut branch = Query::select();
        branch
            .column((hop(), CurrentAttributes::EntityKey))
            .from(outer.table(Entities::Table).alias(Alias::new(self.linked_entity.as_str())))
            .join_as(
                JoinType::Join,
                outer.table(CurrentAttributes::Table),
                hop(),
                Condition::all()
                    .add(SeaExpr::col((hop(), CurrentAttributes::AttributeNameKey)).eq(relationship_id.get()))
                    .add(names_linked),
            )
            .and_where(SeaExpr::col((hop(), CurrentAttributes::AttributeKind)).is_in(relationship_kinds()))
            .and_where(unexpired(SeaExpr::col((hop(), CurrentAttributes::ExpiresAt)), instant_of(outer.standing())));
        self.completed(branch, guard, GuardedRow::Search(outer), inner)
    }

    /// One probe over the Relationship's instances, completed with the type
    /// guard, read from `guarded`, the entities the hop passes over, and the
    /// inner predicate on the entity each instance names.
    fn completed(&self, mut probe: SelectStatement, guard: &HopGuard<'_>, guarded: GuardedRow<'_>, inner: Condition) -> SelectStatement {
        let linked = || Alias::new(self.linked_entity.as_str());
        // One identity row serves both APIs, so a hop over current state keeps
        // the linked entity only where it holds a current state that has not
        // expired (clause 4.22); a hop over a window lands on the Evolutions
        // the history source reads, which hold one already.
        match guarded {
            GuardedRow::Search(outer) => {
                probe.and_where(holds_standing_state(linked(), instant_of(outer.standing())));
            }
            GuardedRow::Catalogue => {}
        }
        // A multi-type guard is a disjunction; adding it as one condition keeps it
        // parenthesised so a second alternative cannot escape the correlation and
        // the attribute-name test to match any entity in the tenant that carries it.
        // The guard is the only reader of the linked entity's search row, so the
        // row is joined only when there is one.
        match guard.types() {
            TypeGuard::AnyType => {}
            TypeGuard::OneOf(types) => {
                let entity_type_name_keys = match guarded {
                    GuardedRow::Search(outer) => {
                        let search = || Alias::new(self.linked_search.as_str());
                        probe.join_as(
                            JoinType::Join,
                            outer.table(EntitySearch::Table),
                            search(),
                            SeaExpr::col((search(), EntitySearch::EntityKey)).equals((linked(), Entities::EntityKey)),
                        );
                        SeaExpr::col((search(), EntitySearch::EntityTypeNameKeys))
                    }
                    GuardedRow::Catalogue => SeaExpr::col((linked(), Entities::EvolutionTypeNameKeys)),
                };
                probe.and_where(type_guard(types, &entity_type_name_keys));
            }
        }
        if let Some(passed_over) = guard.passed_over() {
            probe.and_where(is_none_of(
                SeaExpr::col((linked(), Entities::Id)),
                passed_over.ids().iter().map(Identifier::to_string),
            ));
        }
        // The inner predicate is added as its own condition for the same reason,
        // before any future compilation of it renders a top-level `OR`.
        probe.cond_where(inner);
        probe
    }

    /// The Relationship's current instances joined to the entities they name,
    /// correlated against `outer`.
    fn current_objects(&self, relationship_id: AttributeNameKey, outer: &EntityRowRefs) -> SelectStatement {
        // Fresh alias handles rather than clones: each names the same relation
        // the hop introduced.
        let hop = || Alias::new(self.attributes.as_str());
        let single: SimpleExpr = Func::coalesce([
            SeaExpr::col((hop(), CurrentAttributes::ValueUri)),
            SeaExpr::col((hop(), CurrentAttributes::ValueLongUri)),
        ])
        .into();
        let mut probe = Query::select();
        probe.expr(int_literal(1)).from(outer.table(CurrentAttributes::Table).alias(hop()));
        self.join_objects(&mut probe, SeaExpr::col((hop(), CurrentAttributes::ValueObject)), single);
        self.join_linked_entities(&mut probe, outer.table(Entities::Table));
        probe
            // The correlation is added first: it binds nothing, so the
            // Relationship's dictionary key is still the probe's first bound
            // value, ahead of the guard's types and the inner predicate's operands.
            .and_where(SeaExpr::col((hop(), CurrentAttributes::EntityKey)).eq(outer.entity_key_column()))
            .and_where(SeaExpr::col((hop(), CurrentAttributes::AttributeNameKey)).eq(relationship_id.get()))
            .and_where(SeaExpr::col((hop(), CurrentAttributes::AttributeKind)).is_in(relationship_kinds()))
            // Clause 4.22: a past-due Relationship instance links nothing.
            .and_where(unexpired(SeaExpr::col((hop(), CurrentAttributes::ExpiresAt)), instant_of(outer.standing())));
        probe
    }

    /// Join to `probe` one row per object its instance holds.
    ///
    /// Clause 4.9 follows every object: a Relationship holding one object
    /// keeps it in `single_object`, and one holding several, like a
    /// `ListRelationship`, keeps them in `value_object` as a JSON array of URIs
    /// in written order. Both expand to one row per object through
    /// `jsonb_array_elements_text`, the single object wrapped in a one-element
    /// array. The caller restricts the instance to [`relationship_kinds`]: the
    /// same attribute name may hold another family's `value_object`, which is
    /// no array of objects.
    fn join_objects(&self, probe: &mut SelectStatement, value_object: SimpleExpr, single_object: SimpleExpr) {
        let every_object: SimpleExpr = Func::coalesce([value_object, jsonb_build_array(single_object)]).into();
        probe.join(
            JoinType::Join,
            TableRef::FunctionCall(jsonb_array_elements_text(every_object), Alias::new(self.objects.as_str()).into()),
            Condition::all(),
        );
    }

    /// Join to `probe` the entity each object names in `entities`, a relation
    /// keyed by the Entity's `id`, which is what an object holds (clause 4.5.3).
    fn join_linked_entities(&self, probe: &mut SelectStatement, entities: TableRef) {
        probe.join_as(JoinType::Join, entities, self.linked(), self.is_named());
    }

    /// Whether the entity the hop lands on is the one an object names.
    fn is_named(&self) -> SimpleExpr {
        SeaExpr::col((self.linked(), Entities::Id)).eq(self.object())
    }
}

/// Column `value`: one object, as `jsonb_array_elements_text` names what it
/// expands and as a select of objects passes it on.
///
/// It is always named with the alias of its objects. The alias alone would be
/// read as a column of any enclosing query before it is read as the row of this
/// one.
#[derive(Iden, Clone, Copy)]
#[iden = "value"]
struct ObjectColumn;

/// The alias of the objects the instances `depth` hops into a traversal hold.
fn object_alias(depth: usize) -> String {
    format!("lo{depth}")
}

/// Where a hop's type guard reads the linked entity's types.
#[derive(Debug, Clone, Copy)]
enum GuardedRow<'s> {
    /// The linked entity's `entity_search` row, in the branch the outer rows
    /// given are read in, the linked entity standing at their instant: a hop
    /// over current state, which lands on an Entity holding one.
    Search(&'s EntityRowRefs),
    /// The linked entity's Temporal Evolution the hop already lands on: a hop
    /// over a temporal window, which lands on an Entity holding one.
    Catalogue,
}

/// The attribute kinds whose instances hold objects a hop follows, the
/// families [`hop_families`] names.
pub(crate) fn relationship_kinds() -> Vec<SimpleExpr> {
    hop_families()
        .map(|family| int_literal(i64::from(stored_attribute_kind(family).code())))
        .collect()
}

/// The hop's entity-type constraint against the linked entity's
/// `entity_type_name_keys` column, wherever the hop reads it.
///
/// Clause 4.9 lists the guard's types as alternatives, so the constraint is a
/// disjunction of array-membership tests on the resolved dictionary keys, the
/// same leaf shape a `type` selection renders (clause 4.17), built through the
/// same [`array_contains`] helper so the two cannot drift. A guard type the
/// dictionary never recorded was never carried by any entity, so the resolved
/// guard holds only recorded types, and a hop whose guard holds none is
/// resolved to no target before it renders.
///
/// An array-overlap operator would state the disjunction in one term instead of
/// one arm per type, but it cannot be written here: `&& ARRAY[$1, $2]` puts the
/// placeholders inside square brackets, and sea-query's tokeniser reads a
/// bracketed span as a quoted identifier and copies it out verbatim, leaving the
/// markers unsubstituted and silently aliased onto other binds. Each arm is
/// still a containment test the `entity_type_name_keys` GIN index answers, so the cost of
/// the disjunction is an extra index probe per type rather than a scan.
fn type_guard(types: &[EntityTypeNameKey], entity_type_name_keys: &SimpleExpr) -> SimpleExpr {
    types
        .iter()
        // clone: every arm names the same column
        .fold(Condition::any(), |guard, key| {
            guard.add(array_contains_key(entity_type_name_keys.clone(), key.get()))
        })
        .into()
}

#[cfg(test)]
mod tests {
    use crate::{
        history_source::{HistoryBranch, HistoryOf},
        q_predicate::{
            history_window::HistoryWindow,
            instance_scan::InstanceScan,
            resolved_filter::{HopGuard, TypeGuard},
            traversal::LinkedHop,
        },
    };
    use andromeda_ngsi_ld_lexicon::{time::date_time::NgsiLdDateTime, time_prop::TimeProp};
    use andromeda_ngsi_ld_query::temporal::window::TimeInterval;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey};
    use sea_query::{Alias, Condition, Expr, ExprTrait, Query};

    /// Clause 5.7.4.4 with clause 4.11: a hop in a temporal `q` follows every
    /// target the Relationship named inside the window, so the window's probe
    /// joins the entity its instance names and correlates on the outer entity.
    #[test]
    fn a_windowed_hop_probes_the_window() {
        let start = "2019-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let window = HistoryWindow::builder()
            .branch(HistoryBranch::live())
            .of(HistoryOf::Entity(Expr::col((Alias::new("e"), Alias::new("id")))))
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::After(start))
            .build();
        let inner = Condition::all().add(Expr::col((Alias::new("le1"), Alias::new("entity_key"))).eq(5));
        let probe = LinkedHop::at_depth(1).probe(
            AttributeNameKey::from(4),
            &HopGuard::new(TypeGuard::AnyType, None),
            &InstanceScan::History(&window),
            inner,
        );
        let statement = Query::select().expr(Expr::val(1)).cond_where(probe).to_owned();
        assert_statement_snapshot!("traversal-a-windowed-hop-probes-the-window", statement);
    }

    /// Clause 4.9: a hop's type guard names the types the linked entity
    /// carries; over a window the hop lands on its Temporal Evolution, whose
    /// types the temporal catalogue holds, so no `entity_search` row is read.
    #[test]
    fn a_windowed_hop_guards_types_from_the_temporal_catalogue() {
        let start = "2019-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let window = HistoryWindow::builder()
            .branch(HistoryBranch::live_recorded())
            .of(HistoryOf::Entity(Expr::col((Alias::new("e"), Alias::new("id")))))
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::After(start))
            .build();
        let probe = LinkedHop::at_depth(1).probe(
            AttributeNameKey::from(4),
            &HopGuard::new(TypeGuard::OneOf(vec![EntityTypeNameKey::from(3)]), None),
            &InstanceScan::History(&window),
            Condition::all(),
        );
        let statement = Query::select().expr(Expr::val(1)).cond_where(probe).to_owned();
        assert_statement_snapshot!("traversal-a-windowed-hop-guards-types-from-the-temporal-catalogue", statement);
    }

    /// Clause 4.9: a temporal hop follows every object a history instance
    /// holds, the several objects of a Relationship or a `ListRelationship` in
    /// `value_object` and a single one in `value_uri`, and expands only an instance of those two kinds (2 and 8).
    #[test]
    fn a_windowed_hop_follows_every_object_of_a_history_instance() {
        let start = "2019-01-01T00:00:00Z".parse::<NgsiLdDateTime>().expect("a valid instant").get();
        let window = HistoryWindow::builder()
            .branch(HistoryBranch::live())
            .of(HistoryOf::Entity(Expr::col((Alias::new("e"), Alias::new("id")))))
            .timeproperty(TimeProp::Observed)
            .interval(TimeInterval::After(start))
            .build();
        let probe = LinkedHop::at_depth(1).probe(
            AttributeNameKey::from(4),
            &HopGuard::new(TypeGuard::AnyType, None),
            &InstanceScan::History(&window),
            Condition::all(),
        );
        let statement = Query::select().expr(Expr::val(1)).cond_where(probe).to_owned();
        assert_statement_snapshot!("traversal-a-windowed-hop-follows-every-object-of-a-history-instance", statement);
    }
}
