//! Pins the bytes `QueryIdentity::record` writes, which cursor digests and Entity Map fingerprints hash.

use crate::{
    entity_constraint::EntityConstraint,
    entity_selection::EntitySelection,
    filter::{Filter, compiled_filter::CompiledFilter, language_matching::LanguageMatching, reading::filter_reading::FilterReading},
    geo::compiled_geo_query::CompiledGeoQuery,
    name_stage::{Expanded, Written},
    namespace_expander::EXAMPLE_NAMESPACE,
    pattern::Pattern,
    projection::projected_members::{ProjectedMembers, ScopeRetention},
    query_identity::{IdentifierScope, QueryIdentity},
    scope::scope_query::ScopeQuery,
    type_selection::TypeSelection,
};
use andromeda_ngsi_ld_geometry::{geo_rel::GeoRel, geometry::Geometry};
use andromeda_ngsi_ld_lexicon::{entity_type_iri::EntityTypeIri, identifier::Identifier};
use iri_rs::IriBuf;
use pretty_assertions::assert_eq;

fn expanded(q: &str) -> Filter<Expanded> {
    EXAMPLE_NAMESPACE
        .expanded(q.parse::<Filter<Written>>().expect("a clause 4.9 filter"))
        .expect("the names expand")
}

fn iri(name: &str) -> IriBuf {
    format!("https://example.com/{name}").parse().expect("a valid IRI")
}

fn id(number: u32) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{number}").parse().expect("a valid identifier")
}

fn type_of(name: &str) -> TypeSelection<Expanded> {
    TypeSelection::single(EntityTypeIri::from(iri(name)))
}

fn selector(ids: &[u32], pattern: Option<&str>, type_selection: Option<TypeSelection<Expanded>>) -> EntityConstraint<Expanded> {
    EntityConstraint::builder()
        .ids(ids.iter().copied().map(id).collect())
        .id_pattern(pattern.map(|source| source.parse::<Pattern>().expect("a valid pattern")))
        .type_selection(type_selection)
        .build()
}

fn within(coordinates: &str) -> CompiledGeoQuery {
    CompiledGeoQuery::new(
        GeoRel::Within,
        sonic_rs::from_str::<Geometry>(&format!(r#"{{"type":"Polygon","coordinates":{coordinates}}}"#)).expect("a polygon"),
        "https://uri.etsi.org/ngsi-ld/location".parse().expect("an attribute name"),
    )
}

fn written(identity: &QueryIdentity<'_>) -> String {
    String::from_utf8(identity.record().expect("a writable identity")).expect("a JSON record")
}

#[test]
fn golden_query_identity_of_a_full_query_kept_and_excepted() {
    let selection = EntitySelection::builder()
        .selectors(vec![
            selector(
                &[2, 1],
                None,
                Some(TypeSelection::any_of([type_of("Car"), type_of("Bus")]).expect("two selections")),
            ),
            selector(&[], Some("^urn:ngsi-ld:Vehicle:.*"), Some(type_of("Truck"))),
        ])
        .attrs(vec![iri("speed"), iri("brand")])
        .q(Some(CompiledFilter::new(
            expanded("speed>50;brand==\"x\",\"y\"|seen==2024-01-01T00:00:00Z"),
            LanguageMatching::TagEquality,
        )))
        .geo(Some(within("[[[0,0],[1,0],[1,1],[0,1],[0,0]]]")))
        .scope_q(Some("/Madrid/#".parse::<ScopeQuery>().expect("a scope query")))
        .projected_members(ProjectedMembers::AnyOf {
            attributes: vec![iri("speed")],
            scope: ScopeRetention::Removed,
        })
        .build();
    let csf = FilterReading::of_context_source_filter(&expanded("tier==\"gold\""));
    assert_eq!(
        [
            written(&QueryIdentity::of(&selection, Some(&csf), IdentifierScope::Kept)),
            written(&QueryIdentity::of(&selection, Some(&csf), IdentifierScope::Excepted)),
        ],
        [
            r#"{"entities":{"kept":[{"ids":[],"id_pattern":"^urn:ngsi-ld:Vehicle:.*","types":[{"type":"https://example.com/Truck"}]},{"ids":["urn:ngsi-ld:Vehicle:1","urn:ngsi-ld:Vehicle:2"],"id_pattern":null,"types":[{"type":"https://example.com/Bus"},{"type":"https://example.com/Car"}]}]},"attrs":["https://example.com/brand","https://example.com/speed"],"q":{"any":[{"all":[{"term":{"hops":[],"attribute":"https://example.com/brand","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"text":"x"},{"text":"y"}]},"polarity":"asserted"}}}},{"term":{"hops":[],"attribute":"https://example.com/speed","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"ordered":{"relation":"greater","operand":{"number":50}}},"polarity":"asserted"}}}}]},{"term":{"hops":[],"attribute":"https://example.com/seen","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"date-time":"2024-01-01T00:00:00Z"}]},"polarity":"asserted"}}}}]},"geo":{"georel":"within","geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]},"geoproperty":"https://uri.etsi.org/ngsi-ld/location"},"scope_q":"/Madrid/#","csf":{"term":{"hops":[],"attribute":"https://example.com/tier","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"text":"gold"}]},"polarity":"asserted"}}}},"members":{"any-of":{"attributes":["https://example.com/speed"],"scope":"removed"}}}"#,
            r#"{"entities":{"excepted":[{"type":"https://example.com/Bus"},{"type":"https://example.com/Car"},{"type":"https://example.com/Truck"}]},"attrs":["https://example.com/brand","https://example.com/speed"],"q":{"any":[{"all":[{"term":{"hops":[],"attribute":"https://example.com/brand","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"text":"x"},{"text":"y"}]},"polarity":"asserted"}}}},{"term":{"hops":[],"attribute":"https://example.com/speed","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"ordered":{"relation":"greater","operand":{"number":50}}},"polarity":"asserted"}}}}]},{"term":{"hops":[],"attribute":"https://example.com/seen","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"date-time":"2024-01-01T00:00:00Z"}]},"polarity":"asserted"}}}}]},"geo":{"georel":"within","geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]},"geoproperty":"https://uri.etsi.org/ngsi-ld/location"},"scope_q":"/Madrid/#","csf":{"term":{"hops":[],"attribute":"https://example.com/tier","sub_attributes":[],"terminal":"own-value","test":{"value":{"test":{"equals-any":[{"text":"gold"}]},"polarity":"asserted"}}}},"members":{"any-of":{"attributes":["https://example.com/speed"],"scope":"removed"}}}"#,
        ]
    );
}

#[test]
fn golden_query_identity_of_a_retrieval_and_an_omitting_query() {
    let omitting = EntitySelection::builder()
        .selectors(vec![selector(&[7], None, None)])
        .projected_members(ProjectedMembers::AnyBesides {
            attributes: vec![iri("brand"), iri("speed")],
            scope: ScopeRetention::Removed,
        })
        .build();
    let car = type_of("Car");
    let attrs = [iri("speed"), iri("brand")];
    let retrieval = QueryIdentity::of_retrieval(Some(&car), &attrs);
    assert_eq!(
        [
            written(&QueryIdentity::of(&omitting, None, IdentifierScope::Kept)),
            written(&QueryIdentity::of(&EntitySelection::default(), None, IdentifierScope::Excepted)),
            written(&retrieval),
        ],
        [
            r#"{"entities":{"kept":[{"ids":["urn:ngsi-ld:Vehicle:7"],"id_pattern":null,"types":[]}]},"attrs":[],"q":null,"geo":null,"scope_q":null,"csf":null,"members":{"any-besides":{"attributes":["https://example.com/brand","https://example.com/speed"],"scope":"removed"}}}"#,
            r#"{"entities":{"excepted":[]},"attrs":[],"q":null,"geo":null,"scope_q":null,"csf":null,"members":"unconditional"}"#,
            r#"{"entities":{"excepted":[{"type":"https://example.com/Car"}]},"attrs":["https://example.com/brand","https://example.com/speed"],"q":null,"geo":null,"scope_q":null,"csf":null,"members":"unconditional"}"#,
        ]
    );
}
