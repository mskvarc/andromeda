//! Whether every Entity a type selection walks keeps a member under the
//! query's clause 4.21 projection, read from the carrier census by the page
//! statement itself.
//!
//! An Entity a `pick` or an `omit` would leave with no member is not selected
//! (clauses 5.7.2.5 and 6.3.13), so a page under such a projection tests every
//! Entity it walks, the ones its offset skips included: among 80 000 Vehicles
//! a page at offset 3 500 probes about 4 000 search rows and as many attribute
//! instances, 9 to 12 ms, where walking the members alone takes 0.4 ms. The
//! test keeps every Entity of a type all of whose Entities carry an Attribute
//! the projection keeps, and the carrier census counts the carriers of each
//! Attribute per type, in the same statement as every write of a search row.
//!
//! The coverage is one row the page stores as a materialised CTE. It holds
//! when no attribute instance of the branch has expired and, for each type
//! every selected Entity carries one of, the type has no Entity or some kept
//! Attribute has as many carriers as the type has Entities. The search row
//! and the census keep a name until the expiry sweep rewrites the Entity
//! (clause 4.22), so a counted carrier stands only while no instance has
//! expired. That is read off the earliest expiry of each Entity's instances,
//! one probe of its partial index however large the branch; an expired
//! instance anywhere in the branch sends the page to its tested branch until
//! the sweep removes it. Both counts hold the Entities whose own `expiresAt`
//! has passed until the sweep deletes them, so the coverage holds over every
//! Entity the walk could yield.

use crate::{
    census_total::{census_count, covering_type_keys},
    entity_relations::{EntityRelations, RowSource},
    page_shape::carried_on_rows,
};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    dataset_selector::DatasetFilter,
    entity::compiled::CompiledEntityQuery,
    page_window::PageWindow,
    projection::projected_members::ProjectedMembers,
    standing_instant::StandingInstant,
};
use andromeda_postgresql_query::{one_time_gate::materialized, query_names::QueryNames, standing_instant::instant_of};
use andromeda_postgresql_schema::{census::EntityTypeCarrierCensus, current::Entities};
use andromeda_postgresql_seaquery::{
    branch::qualified,
    cast::cast,
    literal::int_literal,
    pg_array::{is_any_of, is_none_of},
    pg_type::PostgresType,
    scalar_subquery::scalar_subquery,
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey};
use sea_query::{CommonTableExpression, DynIden, Expr, ExprTrait, Func, Iden, Query, SimpleExpr};

/// The CTE the coverage row is stored as, `coverage`.
#[derive(Iden, Clone, Copy)]
#[iden = "coverage"]
struct Coverage;

/// The one column of the coverage row, `covered`.
#[derive(Iden, Clone, Copy)]
#[iden = "covered"]
struct Covered;

/// The Attributes whose carriers keep an Entity a member under the
/// projection, by dictionary key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeptAttributes {
    /// The Attributes a `pick` keeps that the dictionary recorded.
    AnyOf(Vec<AttributeNameKey>),
    /// Every Attribute but the recorded names an `omit` sets apart.
    AnyBesides(Vec<AttributeNameKey>),
}

impl KeptAttributes {
    /// Whether the census row whose name is `attribute` counts a kept
    /// Attribute.
    fn admits(&self, attribute: SimpleExpr) -> SimpleExpr {
        match self {
            KeptAttributes::AnyOf(keys) => is_any_of(attribute, keys.iter().map(|key| key.get())),
            KeptAttributes::AnyBesides(keys) => is_none_of(attribute, keys.iter().map(|key| key.get())),
        }
    }
}

/// What the carrier census reads to tell whether a page's projection keeps
/// every Entity the selection walks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CarrierCoverage {
    /// The types every selected Entity carries one of.
    types: Vec<EntityTypeNameKey>,
    /// The Attributes whose carriers keep an Entity.
    kept: KeptAttributes,
}

impl CarrierCoverage {
    /// The coverage the page of `query` over `window`, read through
    /// `relations`, may be cut behind when `count` asks for its total.
    ///
    /// `None` unless the projection can leave an Entity no member and is the
    /// only filter testing a walked Entity (no `attrs`, `q`, geo-query or
    /// `scopeQ`) and reads the instances of every dataset, which the census
    /// doesn't tell apart, the selection is the type walk and every selector names
    /// types, the page has no `orderBy`, and its rows carry no total: a page
    /// carrying its total counts every match, which the census cannot spare
    /// it. A type the dictionary never recorded is dropped from the covering
    /// types, since no Entity carries it. A `pick` naming no recorded
    /// Attribute keeps no Entity through one, so it is left to the plain
    /// page.
    pub(crate) fn of(
        query: &CompiledEntityQuery,
        names: &QueryNames,
        window: &PageWindow,
        count: CountPolicy,
        relations: &EntityRelations,
    ) -> Option<CarrierCoverage> {
        let selection = &query.selection;
        let projection_alone = selection.member_datasets == DatasetFilter::Unfiltered
            && selection.attrs.is_empty()
            && selection.q.is_none()
            && selection.geo.is_none()
            && selection.scope_q.is_none();
        let walked = match relations.source {
            RowSource::TypeMembers { .. } => true,
            RowSource::Entities => false,
        };
        let uncounted = match carried_on_rows(count, window) {
            CountPolicy::Omit => true,
            CountPolicy::Emit => false,
        };
        if !(projection_alone && walked && uncounted && query.ordering.terms.is_empty()) {
            return None;
        }
        let recorded =
            |projected: &ProjectedMembers| -> Vec<AttributeNameKey> { projected.names().filter_map(|name| names.attributes.get_str(name)).collect() };
        let kept = match &selection.projected_members {
            ProjectedMembers::Unconditional => return None,
            picked @ ProjectedMembers::AnyOf { .. } => {
                let keys = recorded(picked);
                if keys.is_empty() {
                    return None;
                }
                KeptAttributes::AnyOf(keys)
            }
            omitted @ ProjectedMembers::AnyBesides { .. } => KeptAttributes::AnyBesides(recorded(omitted)),
        };
        let types = covering_type_keys(query, names).filter(|types| !types.is_empty())?;
        Some(CarrierCoverage { types, kept })
    }

    /// `coverage AS MATERIALIZED (SELECT <covered> AS covered)`, read in the
    /// branch `schema` (`None` for the live branch) with expiry judged at
    /// `standing`:
    ///
    /// ```sql
    /// SELECT NOT EXISTS (SELECT 1 FROM entities WHERE min_attribute_expires_at <= NOW())
    ///    AND ((<the census count of T>) = 0
    ///         OR EXISTS (SELECT 1 FROM entity_type_carrier_census
    ///                    WHERE entity_type_name_key = T AND attribute_name_key = ANY($kept)
    ///                    GROUP BY attribute_name_key
    ///                    HAVING SUM(carrier_delta)::bigint = (<the census count of T>)))
    ///    AND … one term per type … AS covered
    /// ```
    ///
    /// Each type key is inlined, as every type key is. A type with no Entity
    /// in the branch holds nothing the walk could yield, so it counts as
    /// covered whether its carrier rows are folded away or absent.
    pub(crate) fn stored(&self, schema: Option<&DynIden>, standing: StandingInstant) -> CommonTableExpression {
        let expired = Query::select()
            .expr(int_literal(1))
            .from(qualified(schema, Entities::Table))
            .and_where(Expr::col(Entities::MinAttributeExpiresAt).lte(instant_of(standing)))
            .take();
        let covered = self.types.iter().fold(Expr::exists(expired).not(), |covered, entity_type| {
            covered.and(self.type_covered(*entity_type, schema))
        });
        materialized(Query::select().expr_as(covered, Covered).take(), Coverage)
    }

    /// `(SELECT covered FROM coverage)`: the gate of the branch that walks
    /// the selection untested.
    pub(crate) fn covered() -> SimpleExpr {
        Query::select().column(Covered).from(Coverage).take().into()
    }

    /// `(SELECT NOT covered FROM coverage)`: the gate of the branch that tests
    /// every walked Entity.
    pub(crate) fn uncovered() -> SimpleExpr {
        Query::select().expr(Expr::col(Covered).not()).from(Coverage).take().into()
    }

    /// Whether `entity_type` has no Entity or a kept Attribute whose carriers
    /// number its Entities.
    fn type_covered(&self, entity_type: EntityTypeNameKey, schema: Option<&DynIden>) -> SimpleExpr {
        let entities = || scalar_subquery(census_count(&[entity_type], schema));
        let carriers = cast(Func::sum(Expr::col(EntityTypeCarrierCensus::CarrierDelta)).into(), PostgresType::Bigint);
        let carried = Query::select()
            .expr(int_literal(1))
            .from(qualified(schema, EntityTypeCarrierCensus::Table))
            .and_where(Expr::col(EntityTypeCarrierCensus::EntityTypeNameKey).eq(int_literal(i64::from(entity_type.get()))))
            .and_where(self.kept.admits(Expr::col(EntityTypeCarrierCensus::AttributeNameKey)))
            .group_by_col(EntityTypeCarrierCensus::AttributeNameKey)
            .and_having(carriers.eq(entities()))
            .take();
        entities().eq(int_literal(0)).or(Expr::exists(carried))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        carrier_coverage::{CarrierCoverage, KeptAttributes},
        carrier_coverage_fixtures::names,
        entity_relations::EntityRelations,
        geo_page_fixtures::iri,
    };
    use andromeda_ngsi_ld_query::{
        count_policy::CountPolicy,
        dataset_selector::DatasetFilter,
        entity::compiled::CompiledEntityQuery,
        entity_constraint::EntityConstraint,
        entity_selection::EntitySelection,
        filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching},
        name_stage::Written,
        namespace_expander::EXAMPLE_NAMESPACE,
        ordering::{compiled_ordering_term::CompiledOrderingTerm, expanded_ordering_target::ExpandedOrderingTarget, ordering_direction::OrderingDirection},
        page_window::PageWindow,
        projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm, projected_members::ProjectedMembers},
        scope::scope_query::ScopeQuery,
        standing_instant::StandingInstant,
        type_selection::TypeSelection,
    };
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey};
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, DynIden, IntoIden, Query, SelectStatement, WithClause};

    fn attribute(name: &str) -> ExpandedProjectionTerm {
        ExpandedProjectionTerm::Attribute {
            iri: iri(name),
            linked: Vec::new(),
        }
    }

    /// The Vehicles under `projection`.
    fn vehicles_under(projection: &ExpandedProjection) -> CompiledEntityQuery {
        let selection = EntitySelection::builder()
            .selectors(vec![
                EntityConstraint::builder()
                    .type_selection(Some(TypeSelection::single(iri("Vehicle").into())))
                    .build(),
            ])
            .projected_members(ProjectedMembers::of(projection))
            .build();
        CompiledEntityQuery::builder().selection(selection).build()
    }

    /// The Vehicles under `pick=speed,status`.
    fn picked_vehicles() -> CompiledEntityQuery {
        vehicles_under(&ExpandedProjection::builder().pick(vec![attribute("speed"), attribute("status")]).build())
    }

    /// The coverage of the page of `query` over `window` with the total `count`
    /// asks for.
    fn coverage(query: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> Option<CarrierCoverage> {
        let relations = EntityRelations::for_query(query, &names().types, None);
        CarrierCoverage::of(query, &names(), window, count, &relations)
    }

    fn first_page() -> PageWindow {
        PageWindow::offset(100, 0)
    }

    /// The coverage row of `coverage` and both gates, read in `schema`.
    fn gated(coverage: &CarrierCoverage, schema: Option<&DynIden>) -> SelectStatement {
        Query::select()
            .expr(CarrierCoverage::covered())
            .expr(CarrierCoverage::uncovered())
            .with_cte(WithClause::new().cte(coverage.stored(schema, StandingInstant::WhenRead)).to_owned())
            .take()
    }

    /// A pick of recorded Attributes over one type reads the carriers of
    /// those Attributes under that type, at an offset and on a cursor alike.
    #[test]
    fn a_pick_over_a_type_reads_the_carriers_of_its_recorded_attributes() {
        let expected = CarrierCoverage {
            types: vec![EntityTypeNameKey::from(7)],
            kept: KeptAttributes::AnyOf(vec![AttributeNameKey::from(31), AttributeNameKey::from(32)]),
        };
        let past_v1 = PageWindow::after(100, "urn:ngsi-ld:Vehicle:v1".parse().expect("valid URI"));
        for window in [first_page(), PageWindow::offset(100, 40_000), past_v1] {
            assert_eq!(coverage(&picked_vehicles(), &window, CountPolicy::Omit), Some(expected.clone()), "{window:?}");
        }
    }

    /// Clause 6.3.13: past a cursor the total is a count of its own, so the
    /// page reads the census; a first page that carries its total counts every
    /// match and keeps the plain page.
    #[test]
    fn only_a_page_whose_rows_carry_no_total_reads_the_census() {
        let past_v1 = PageWindow::after(100, "urn:ngsi-ld:Vehicle:v1".parse().expect("valid URI"));
        assert!(coverage(&picked_vehicles(), &past_v1, CountPolicy::Emit).is_some());
        assert_eq!(coverage(&picked_vehicles(), &first_page(), CountPolicy::Emit), None);
    }

    /// The census counts the Entities carrying an Attribute in any dataset, so
    /// it says nothing of those that carry it in a named one.
    #[test]
    fn a_page_beside_a_dataset_does_not_read_the_census() {
        let mut query = picked_vehicles();
        query.selection.member_datasets = DatasetFilter::DefaultOnly;
        assert_eq!(coverage(&query, &first_page(), CountPolicy::Omit), None);
    }

    /// An `omit` of `id` and `type` keeps an Entity through every Attribute
    /// but those it sets apart, so it reads every other Attribute's carriers.
    #[test]
    fn an_omit_reads_the_carriers_of_every_attribute_it_does_not_set_apart() {
        let query = vehicles_under(
            &ExpandedProjection::builder()
                .omit(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type, attribute("speed")])
                .build(),
        );
        let omitted = coverage(&query, &first_page(), CountPolicy::Omit).expect("an omit of id and type reads the census");
        assert_eq!(omitted.kept, KeptAttributes::AnyBesides(vec![AttributeNameKey::from(31)]));
        assert_statement_snapshot!(
            "carrier-coverage-an-omit-reads-the-carriers-of-every-attribute-it-does-not-set-apart",
            gated(&omitted, None)
        );
    }

    /// The coverage holds when no instance of the branch has expired and each
    /// type every selected Entity carries one of has a kept Attribute carried
    /// by all its Entities; each gate reads the one stored row.
    #[test]
    fn the_coverage_row_tests_expiry_once_and_each_type_by_its_census() {
        let mut query = picked_vehicles();
        query.selection.selectors.push(
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri("Bus").into())))
                .build(),
        );
        let both = coverage(&query, &first_page(), CountPolicy::Omit).expect("a pick over two types reads the census");
        assert_eq!(both.types, vec![EntityTypeNameKey::from(7), EntityTypeNameKey::from(8)]);
        assert_statement_snapshot!(
            "carrier-coverage-the-coverage-row-tests-expiry-once-and-each-type-by-its-census",
            gated(&both, None)
        );
    }

    /// A type with no Entity in the branch, whose carrier rows are folded away
    /// or never written, holds nothing the walk could yield, so its term
    /// holds on a census count of zero beside the carriers' comparison.
    #[test]
    fn a_type_with_no_entity_counts_as_covered() {
        let picked = coverage(&picked_vehicles(), &first_page(), CountPolicy::Omit).expect("a pick over a type reads the census");
        assert_statement_snapshot!("carrier-coverage-a-type-with-no-entity-counts-as-covered", gated(&picked, None));
    }

    /// A Snapshot's page reads the census and the expiries of its own branch.
    #[test]
    fn a_snapshot_reads_the_coverage_of_its_branch() {
        let schema: DynIden = Alias::new("snap_5").into_iden();
        let picked = coverage(&picked_vehicles(), &first_page(), CountPolicy::Omit).expect("a pick over a type reads the census");
        assert_statement_snapshot!("carrier-coverage-a-snapshot-reads-the-coverage-of-its-branch", gated(&picked, Some(&schema)));
    }

    /// A projection that keeps every Entity, a filter beside it, an ordering,
    /// a selection not driven by the type walk and a pick of names no Entity
    /// ever carried all keep the plain page.
    #[test]
    fn a_page_the_census_cannot_spare_a_test_keeps_the_plain_page() {
        let by_id = vehicles_under(&ExpandedProjection::builder().pick(vec![ExpandedProjectionTerm::Id, attribute("speed")]).build());
        let unrecorded = vehicles_under(&ExpandedProjection::builder().pick(vec![attribute("neverWritten")]).build());
        let mut filtered = picked_vehicles();
        filtered.selection.q = Some(CompiledFilter::new(
            EXAMPLE_NAMESPACE
                .expanded("\"https://example.com/speed\">1".parse::<Filter<Written>>().expect("valid q"))
                .expect("the names expand"),
            LanguageMatching::TagEquality,
        ));
        let mut listed = picked_vehicles();
        listed.selection.attrs = vec![iri("speed")];
        let mut scoped = picked_vehicles();
        scoped.selection.scope_q = Some("/a".parse::<ScopeQuery>().expect("valid scope query"));
        let mut ordered = picked_vehicles();
        ordered.ordering.terms = vec![CompiledOrderingTerm {
            target: ExpandedOrderingTarget::ModifiedAt,
            direction: OrderingDirection::Desc,
            collation: None,
        }];
        let mut identified = picked_vehicles();
        identified.selection.selectors[0].ids = vec!["urn:ngsi-ld:Vehicle:v1".parse().expect("valid URI")];
        let mut untyped = picked_vehicles();
        untyped.selection.selectors = vec![EntityConstraint::builder().build()];
        for (case, query) in [
            ("pick of id", by_id),
            ("pick of unrecorded names", unrecorded),
            ("q", filtered),
            ("attrs", listed),
            ("scopeQ", scoped),
            ("orderBy", ordered),
            ("identifiers", identified),
            ("no type", untyped),
        ] {
            assert_eq!(coverage(&query, &first_page(), CountPolicy::Omit), None, "{case}");
        }
    }
}
