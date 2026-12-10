//! The queries, dictionaries and renderings the stage 1 tests share.

use crate::stage1::{Stage1Query, build_stage1_entity_ids};
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry, positive_distance::PositiveDistance};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, temporal_format::TemporalFormat, time::date_time::NgsiLdDateTime, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    count_policy::CountPolicy,
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::Expanded,
    page_window::PageWindow,
    pattern::Pattern,
    scope::scope_query::ScopeQuery,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_postgresql_query::{
    history_source::{
        HistoryBranch,
        attribute_holders::{AttributeHolders, HolderType},
    },
    query_names::QueryNames,
};
use andromeda_postgresql_stored_values::{attribute_name_key::AttributeNameKey, entity_type_name_key::EntityTypeNameKey, resolved_names::ResolvedNames};
use chrono::{DateTime, Utc};
use iri_rs::IriBuf;
use sea_query::SelectStatement;
use std::str::FromStr;

/// The UTC instant `raw` spells in RFC 3339.
pub(super) fn instant(raw: &str) -> DateTime<Utc> {
    raw.parse::<NgsiLdDateTime>().expect("valid instant").get()
}

/// The identifiers `raw` spells.
pub(super) fn ids(raw: &[&str]) -> Vec<Identifier> {
    raw.iter().map(|id| id.parse().expect("valid URI")).collect()
}

/// The IRI `value` spells.
pub(super) fn iri(value: &str) -> IriBuf {
    IriBuf::new(value.to_string()).expect("valid IRI")
}

/// The type dictionary with the one type the selector tests name.
pub(super) fn vehicle_is_known() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::default(),
        types: ResolvedNames::from_pairs([(
            "https://uri.etsi.org/ngsi-ld/default-context/Vehicle".parse().expect("valid type name"),
            EntityTypeNameKey::from(3),
        )]),
        ..QueryNames::default()
    }
}

/// A `GeoJSON` point reference geometry, for tests that vary the relation
/// rather than the geometry.
pub(super) fn point(coordinates: &serde_json::Value) -> Geometry {
    serde_json::from_value::<Geometry>(serde_json::json!({ "type": "Point", "coordinates": coordinates })).expect("point parses")
}

/// A query with every filter absent, for tests that vary one part at a time.
pub(super) fn minimal_compiled() -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(TemporalWindow::builder().timeproperty(TimeProp::Observed).build())
        .instances(InstanceSelection::builder().build())
        .representation(
            Representation::builder()
                .format(TemporalFormat::Normalized)
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

/// The Stage 1 result statement.
pub(super) fn built(compiled: &CompiledTemporalQuery, names: &QueryNames) -> SelectStatement {
    built_windowed(compiled, &PageWindow::offset(20, 0), names)
}

/// The Stage 1 result statement of the page `window` selects.
pub(super) fn built_windowed(compiled: &CompiledTemporalQuery, window: &PageWindow, names: &QueryNames) -> SelectStatement {
    build_stage1_entity_ids(&HistoryBranch::live(), compiled, window, CountPolicy::Omit, names)
        .expect("valid temporal query")
        .select
}

/// The count statement of a counted query.
pub(super) fn built_count(compiled: &CompiledTemporalQuery, names: &QueryNames) -> SelectStatement {
    build_stage1_entity_ids(&HistoryBranch::live(), compiled, &PageWindow::offset(20, 0), CountPolicy::Emit, names)
        .expect("valid temporal query")
        .count
        .expect("count requested")
}

/// The `Vehicle` type the selector tests name.
pub(super) fn vehicle() -> TypeSelection<Expanded> {
    TypeSelection::single(iri("https://uri.etsi.org/ngsi-ld/default-context/Vehicle").into())
}

/// A query with every filter absent but the entity selectors `selectors`.
pub(super) fn typed(selectors: Vec<EntityConstraint<Expanded>>) -> CompiledTemporalQuery {
    let mut compiled = minimal_compiled();
    compiled.entities.selectors = selectors;
    compiled
}

/// A selector of the `Vehicle` type alone.
pub(super) fn vehicle_selector() -> EntityConstraint<Expanded> {
    EntityConstraint::builder().type_selection(Some(vehicle())).build()
}

/// The attribute names the `attrs`, `q` and window tests resolve: `speed` at
/// key 7, held by 12 streams of type 3, and `address` at 9, held by 50 000
/// streams of type 3.
pub(super) fn speed_and_address() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::from_pairs([
            ("https://example.com/speed".parse().expect("valid attribute name"), AttributeNameKey::from(7)),
            ("https://example.com/address".parse().expect("valid attribute name"), AttributeNameKey::from(9)),
        ]),
        types: ResolvedNames::default(),
        holders: holders_of(3, &[(7, 12), (9, 50_000)]),
        ..QueryNames::default()
    }
}

/// The census holders of the attributes `streams` names, each held by its
/// number of streams of the type keyed `type_key`.
fn holders_of(type_key: i32, streams: &[(i32, u64)]) -> AttributeHolders {
    AttributeHolders::new(streams.iter().map(|&(attribute, streams)| {
        (
            AttributeNameKey::from(attribute),
            HolderType {
                type_key: EntityTypeNameKey::from(type_key),
                streams,
            },
        )
    }))
}

/// The names the step tests resolve: the type `Sensor` at key 1,
/// `temperature` at 1 and `location` at 2, each held by 12 streams of `Sensor`.
pub(super) fn sensor_names() -> QueryNames {
    QueryNames {
        attributes: ResolvedNames::from_pairs([
            (
                "https://uri.etsi.org/ngsi-ld/default-context/temperature"
                    .parse()
                    .expect("valid attribute name"),
                AttributeNameKey::from(1),
            ),
            (
                "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
                AttributeNameKey::from(2),
            ),
        ]),
        types: ResolvedNames::from_pairs([(
            "https://uri.etsi.org/ngsi-ld/default-context/Sensor".parse().expect("valid type name"),
            EntityTypeNameKey::from(1),
        )]),
        holders: holders_of(1, &[(1, 12), (2, 12)]),
        ..QueryNames::default()
    }
}

/// A query of the `Sensor` type over the window `before
/// 2030-01-01T00:00:00Z` on `observedAt`, every other filter absent.
pub(super) fn sensors() -> CompiledTemporalQuery {
    let mut compiled = typed(vec![
        EntityConstraint::builder()
            .type_selection(Some(TypeSelection::single(iri("https://uri.etsi.org/ngsi-ld/default-context/Sensor").into())))
            .build(),
    ]);
    compiled.window.interval = TimeInterval::Before(instant("2030-01-01T00:00:00Z"));
    compiled
}

/// `compiled` over the window `after 2026-10-18T03:00:00Z`, which opens at an
/// instant and so takes the window's step when no other step applies.
pub(super) fn opened(mut compiled: CompiledTemporalQuery) -> CompiledTemporalQuery {
    compiled.window.interval = TimeInterval::After(instant("2026-10-18T03:00:00Z"));
    compiled
}

/// A query of the selector `idPattern=<raw>`, of the type `ty` of the default
/// context when one is named, over the window of [`sensors`].
pub(super) fn id_pattern(ty: Option<&str>, raw: &str) -> CompiledTemporalQuery {
    let mut compiled = sensors();
    compiled.entities.selectors = vec![
        EntityConstraint::builder()
            .type_selection(ty.map(|ty| TypeSelection::single(iri(&format!("https://uri.etsi.org/ngsi-ld/default-context/{ty}")).into())))
            .id_pattern(Some(raw.parse::<Pattern>().expect("valid pattern")))
            .build(),
    ];
    compiled
}

/// A query of the `Sensor` type with `scopeQ=<raw>`, over the window of
/// [`sensors`].
pub(super) fn scope_query(raw: &str) -> CompiledTemporalQuery {
    let mut compiled = sensors();
    compiled.entities.scope_q = Some(raw.parse::<ScopeQuery>().expect("valid scope query"));
    compiled
}

/// A query of the `Sensor` type with the geoquery `georel` around the point
/// `coordinates` on `location`, over the window of [`sensors`].
pub(super) fn geo_query(georel: GeoRel, coordinates: &serde_json::Value) -> CompiledTemporalQuery {
    let mut compiled = sensors();
    compiled.entities.geo = Some(CompiledGeoQuery::new(
        georel,
        point(coordinates),
        "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
    ));
    compiled
}

/// A query of the `Sensor` type with `georel` against the square of 0.01
/// degrees from 4.5, 52.5 on `location`, over the window of [`sensors`].
pub(super) fn square_query(georel: GeoRel) -> CompiledTemporalQuery {
    let mut compiled = sensors();
    let square = serde_json::from_value::<Geometry>(serde_json::json!({
        "type": "Polygon",
        "coordinates": [[[4.5, 52.5], [4.51, 52.5], [4.51, 52.51], [4.5, 52.51], [4.5, 52.5]]]
    }))
    .expect("polygon parses");
    compiled.entities.geo = Some(CompiledGeoQuery::new(
        georel,
        square,
        "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
    ));
    compiled
}

/// A query of the `Sensor` type with `georel=near;maxDistance==<metres>`
/// around `longitude`, 52.5 on `location`, over the window of [`sensors`].
pub(super) fn near_query(longitude: f64, metres: &str) -> CompiledTemporalQuery {
    geo_query(
        GeoRel::Near {
            max_distance: Some(PositiveDistance::from_str(metres).expect("positive distance")),
            min_distance: None,
        },
        &serde_json::json!([longitude, 52.5]),
    )
}

/// A query of the `Sensor` type with `georel=within` the square 0.02 degree
/// wide around 4.5, 52.5 on `location`, over the hour from
/// 2026-11-30T10:00:00Z on `observedAt`.
pub(super) fn within_the_hour() -> CompiledTemporalQuery {
    let mut compiled = sensors();
    compiled.window.interval = TimeInterval::Between {
        from: instant("2026-11-30T10:00:00Z"),
        to: instant("2026-11-30T11:00:00Z"),
    };
    compiled.entities.geo = Some(CompiledGeoQuery::new(
        GeoRel::Within,
        serde_json::from_value::<Geometry>(serde_json::json!({
            "type": "Polygon",
            "coordinates": [[[4.49, 52.49], [4.51, 52.49], [4.51, 52.51], [4.49, 52.51], [4.49, 52.49]]],
        }))
        .expect("polygon parses"),
        "https://uri.etsi.org/ngsi-ld/location".parse().expect("valid attribute name"),
    ));
    compiled
}

/// `compiled` with its window on `axis`.
pub(super) fn on_axis(mut compiled: CompiledTemporalQuery, axis: TimeProp) -> CompiledTemporalQuery {
    compiled.window.timeproperty = axis;
    compiled
}

/// The counted stage 1 of `compiled` over `branch` and `window`, under
/// [`sensor_names`].
pub(super) fn stage1_on(branch: &HistoryBranch, compiled: &CompiledTemporalQuery, window: &PageWindow) -> Stage1Query {
    build_stage1_entity_ids(branch, compiled, window, CountPolicy::Emit, &sensor_names()).expect("valid temporal query")
}

/// The counted stage 1 of `compiled` over the live branch's recorded rows
/// alone, its first page of 20, under [`sensor_names`].
pub(super) fn recorded_stage1(compiled: &CompiledTemporalQuery) -> Stage1Query {
    stage1_on(&HistoryBranch::live_recorded(), compiled, &PageWindow::offset(20, 0))
}

/// The candidate read of the gated page `sql`, without its bound.
pub(super) fn candidates_of(sql: &str) -> &str {
    let marker = r#""candidates" AS  MATERIALIZED ("#;
    let start = sql.find(marker).map_or_else(|| panic!("{marker} in {sql}"), |at| at + marker.len());
    let end = start + sql[start..].find(" LIMIT ").unwrap_or_else(|| panic!("a bounded read: {sql}"));
    &sql[start..end]
}

/// The matches the branch of the gated page `sql` answers from the stored
/// walk take, behind their gate: the walk's first matches once the walks
/// fill the page, its full walk past the bound.
pub(super) fn answered_of(sql: &str) -> &str {
    let marker = r#"FROM "dense_walk" WHERE "dense_walk"."matched""#;
    let start = sql.find(marker).unwrap_or_else(|| panic!("{marker} in {sql}"));
    let end = start + sql[start..].find(r#"AS "first_matches""#).unwrap_or_else(|| panic!("the first matches: {sql}"));
    &sql[start..end]
}

/// The Evolutions the gated page `sql` stores its walk over, under `e`.
pub(super) fn walked_of(sql: &str) -> &str {
    let marker = r#"AS "matched" FROM (SELECT * FROM "#;
    let start = sql.find(marker).map_or_else(|| panic!("{marker} in {sql}"), |at| at + marker.len());
    let end = start + sql[start..].find(r#" ORDER BY "e"."id""#).unwrap_or_else(|| panic!("the ordered walk: {sql}"));
    &sql[start..end]
}
