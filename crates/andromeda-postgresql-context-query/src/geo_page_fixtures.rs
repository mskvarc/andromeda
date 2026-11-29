//! The queries the page shape, geo page, keyed page, filter read, keyed
//! count and walk stream tests share: the Entities of type `Sensor`, those of
//! type `Sensor` or `Gateway`, and those within the square from `[0, 40]` to
//! `[10, 50]`, read against a dictionary that has recorded `location`; the
//! ordering terms the ordered page tests build; and the order a head
//! statement restates, which they compare.

use crate::entity::{EntityQuery, build_query};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity::compiled::CompiledEntityQuery,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching, value_path::ValuePath},
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::Written,
    namespace_expander::EXAMPLE_NAMESPACE,
    ordering::{compiled_ordering_term::CompiledOrderingTerm, expanded_ordering_target::ExpandedOrderingTarget, ordering_direction::OrderingDirection},
    page_window::PageWindow,
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_query::query_names::QueryNames;
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
use iri_rs::IriBuf;
use sea_query::{PostgresQueryBuilder, SelectStatement};

/// The expanded `observationSpace`, a `GeoProperty` the core context names.
pub(crate) const OBSERVATION_SPACE: &str = "https://uri.etsi.org/ngsi-ld/observationSpace";

/// `temperature` at key 12, `hasTrip` at 14, `status` at 15, `calibration`
/// at 16, `inspection` at 17, `location` at 9 and `observationSpace` at 42;
/// the type `Sensor` at key 3 and `Gateway` at 4.
pub(crate) fn names() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::from_pairs(
            [("temperature", 12), ("hasTrip", 14), ("status", 15), ("calibration", 16), ("inspection", 17)]
                .map(|(name, key)| (format!("https://example.com/{name}").parse().expect("valid name"), AttributeNameKey::from(key)))
                .into_iter()
                .chain([
                    (LOCATION.as_str().parse().expect("valid name"), AttributeNameKey::from(9)),
                    (OBSERVATION_SPACE.parse().expect("valid name"), AttributeNameKey::from(42)),
                ]),
        ),
        types: ResolvedNames::from_pairs([("Sensor", 3), ("Gateway", 4)].map(|(name, key)| {
            (
                format!("https://example.com/{name}").parse().expect("valid type name"),
                EntityTypeNameKey::from(key),
            )
        })),
        ..QueryNames::default()
    }
}

/// An IRI of the example vocabulary.
pub(crate) fn iri(name: &str) -> IriBuf {
    IriBuf::new(format!("https://example.com/{name}")).expect("valid IRI")
}

/// The Entities of type `Sensor`.
pub(crate) fn sensors() -> CompiledEntityQuery {
    let selection = EntitySelection::builder()
        .selectors(vec![
            EntityConstraint::builder()
                .type_selection(Some(TypeSelection::single(iri("Sensor").into())))
                .build(),
        ])
        .build();
    CompiledEntityQuery::builder().selection(selection).build()
}

/// The Entities of type `Sensor` or `Gateway`, a clause 4.17 selection of
/// two alternatives.
pub(crate) fn sensors_and_gateways() -> CompiledEntityQuery {
    let selection = EntitySelection::builder()
        .selectors(vec![
            EntityConstraint::builder()
                .type_selection(TypeSelection::of_alternatives(vec![vec![iri("Sensor").into()], vec![iri("Gateway").into()]]))
                .build(),
        ])
        .build();
    CompiledEntityQuery::builder().selection(selection).build()
}

/// The Entities of type `Sensor` whose `location` lies within the square.
pub(crate) fn sensors_within_square() -> CompiledEntityQuery {
    let square = serde_json::from_value::<Geometry>(serde_json::json!({
        "type": "Polygon",
        "coordinates": [[[0.0, 40.0], [10.0, 40.0], [10.0, 50.0], [0.0, 50.0], [0.0, 40.0]]],
    }))
    .expect("square parses");
    let mut query = sensors();
    query.selection.geo = Some(CompiledGeoQuery::new(
        GeoRel::Within,
        square,
        LOCATION.as_str().parse().expect("valid attribute name"),
    ));
    query
}

/// `query` filtered by the `q` expression `q`.
pub(crate) fn filtered(mut query: CompiledEntityQuery, q: &str) -> CompiledEntityQuery {
    query.selection.q = Some(CompiledFilter::new(
        EXAMPLE_NAMESPACE
            .expanded(q.parse::<Filter<Written>>().expect("valid q"))
            .expect("the names expand"),
        LanguageMatching::TagEquality,
    ));
    query
}

/// The first offset page of 100.
pub(crate) fn first_page() -> PageWindow {
    PageWindow::offset(100, 0)
}

/// The page of 100 past `urn:ngsi-ld:Sensor:s1`.
pub(crate) fn past_first_sensor() -> PageWindow {
    PageWindow::after(100, "urn:ngsi-ld:Sensor:s1".parse().expect("valid URI"))
}

/// `query` built over `window` on the live branch, with the total `count`
/// asks for.
pub(crate) fn built(query: &CompiledEntityQuery, window: &PageWindow, count: CountPolicy) -> EntityQuery {
    build_query(&ContextTarget::Live, query, window, count, &names()).expect("valid entity query")
}

/// A term ordering by `target` in `direction`, under the default collation.
pub(crate) fn ordering_term(target: ExpandedOrderingTarget, direction: OrderingDirection) -> CompiledOrderingTerm {
    CompiledOrderingTerm {
        target,
        direction,
        collation: None,
    }
}

/// The own value of the Attribute whose expanded name is `attribute`.
pub(crate) fn own_value(attribute: &str) -> ExpandedOrderingTarget {
    ExpandedOrderingTarget::Attribute(ValuePath::simple(attribute.parse().expect("valid attribute name")))
}

/// The order the head statement `select` restates on the columns its page
/// projected its keys under.
pub(crate) fn head_order(select: &SelectStatement) -> String {
    let sql = select.to_string(PostgresQueryBuilder);
    sql.rsplit_once(r#"AS "stored" ON TRUE "#).map_or(sql.as_str(), |(_, order)| order).to_owned()
}
