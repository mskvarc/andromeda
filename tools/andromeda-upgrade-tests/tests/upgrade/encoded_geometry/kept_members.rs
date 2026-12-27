//! Of the members written beside a string's positions, the upgrade keeps the
//! `bbox`, each number the double a write reads, and an `id` that is a string
//! other than the NGSI-LD Null, as written, and drops every other member. An
//! escape of a NUL character or of an unpaired surrogate, which a release
//! passed over in a foreign member, keeps no string from converting, an `id`
//! holding one is dropped, and a member whose name holds one is never read as
//! the `id`. A foreign member nested deeper than the server's JSON functions
//! read keeps no string from converting either. Every row reads back through
//! the broker's own decoders.

use crate::{
    encoded_geometry::{
        converted::{current_instance, written_form},
        written::{FOOTPRINT, escaped},
    },
    fixtures::{
        current_state::{insert_encoded_geometry_attribute, insert_entity, intern_attribute},
        rehearsal::at,
        statements::read_documents,
        test_error::UpgradeTestError,
    },
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The positions of every case but the elevated one.
const POINT: &str = r#"{"type":"Point","coordinates":[1,2]}"#;

/// The positions of the elevated case.
const ELEVATED_POINT: &str = r#"{"type":"Point","coordinates":[1,2,30]}"#;

/// The expanded name a write stores a `bbox` under.
const BBOX: &str = "https://purl.org/geojson/vocab#bbox";

/// How many arrays deep the foreign member of [`deep_case`] nests, past the
/// depth the server's JSON functions read, which a release read unbounded.
const DEEP_NESTING: usize = 100_000;

/// One written string and what the upgrade keeps of it.
struct Case {
    /// The string, its escapes spelled with `#` for a backslash.
    text: String,
    /// The positions the string encodes, written alone.
    positions: &'static str,
    /// The `id` kept.
    id: Option<String>,
    /// The items of the `bbox` kept, as the stored document holds them.
    bbox: Option<Value>,
}

impl Case {
    /// A case at [`POINT`].
    fn at_point(text: &str, id: Option<String>, bbox: Option<Value>) -> Case {
        Case {
            text: escaped(text),
            positions: POINT,
            id,
            bbox,
        }
    }

    /// The members the stored document holds, `None` for none.
    fn members(&self) -> Option<Value> {
        match (&self.id, &self.bbox) {
            (None, None) => None,
            (Some(id), None) => Some(json!({"@id": id})),
            (None, Some(bbox)) => Some(json!({BBOX: [{"@list": bbox}]})),
            (Some(id), Some(bbox)) => Some(json!({"@id": id, BBOX: [{"@list": bbox}]})),
        }
    }
}

/// The `@value` items of a stored `bbox` holding `numbers`.
fn listed(numbers: &[Value]) -> Value {
    Value::from(numbers.iter().map(|number| json!({"@value": number})).collect::<Vec<Value>>())
}

/// An `id` that is no IRI, `@foo` included, is kept as written, and so are an
/// escaped backslash before `u0000` and a pair of surrogate escapes. A number
/// that rounds to zero, signed or not, is stored as the zero a write stores,
/// and a long spelling as its nearest double. An `id` before a member whose
/// name is `id` once an escape of a NUL character is taken out of it is kept.
fn cases() -> Vec<Case> {
    let paired = char::from_u32(0x1F600).expect("a scalar value");
    vec![
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":7}"#, None, None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"urn:ngsi-ld:null"}"#, None, None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"crs":{"type":"name"},"title":"post"}"#, None, None),
        Case::at_point(POINT, None, None),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"bbox":[0.5,1.5,2.5,3.5],"id":7}"#,
            None,
            Some(listed(&[json!(0.5), json!(1.5), json!(2.5), json!(3.5)])),
        ),
        Case {
            text: r#"{"type":"Point","coordinates":[1,2,30],"bbox":[0.5,1.5,-10.5,2.5,3.5,120.5],"id":"geometry-7"}"#.to_owned(),
            positions: ELEVATED_POINT,
            id: Some("geometry-7".to_owned()),
            bbox: Some(listed(&[json!(0.5), json!(1.5), json!(-10.5), json!(2.5), json!(3.5), json!(120.5)])),
        },
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"bbox":[177.5,-20.5,-178.5,-16.5],"id":"urn:ngsi-ld:Geometry:across"}"#,
            Some("urn:ngsi-ld:Geometry:across".to_owned()),
            Some(listed(&[json!(177.5), json!(-20.5), json!(-178.5), json!(-16.5)])),
        ),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"bbox":[-0.0,1e-400,13.30000000000000071,-1e-400]}"#,
            None,
            Some(listed(&[json!(0), json!(0), json!(13.3), json!(0)])),
        ),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":""}"#, Some(String::new()), None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"_:b0"}"#, Some("_:b0".to_owned()), None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"@foo"}"#, Some("@foo".to_owned()), None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"two words"}"#, Some("two words".to_owned()), None),
        Case::at_point(
            &format!(r#"{{"type":"Point","coordinates":[1,2],"id":"x{}y"}}"#, char::REPLACEMENT_CHARACTER),
            Some(format!("x{}y", char::REPLACEMENT_CHARACTER)),
            None,
        ),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"note":"a#u0000b","id":"urn:x"}"#,
            Some("urn:x".to_owned()),
            None,
        ),
        Case::at_point(
            r##"{"type":"Point","coordinates":[1,2],"#u0000key":1,"id":"urn:y"}"##,
            Some("urn:y".to_owned()),
            None,
        ),
        Case::at_point(
            r##"{"type":"Point","coordinates":[1,2],"note":"#ud800","bbox":[1,2,1,2]}"##,
            None,
            Some(listed(&[json!(1), json!(2), json!(1), json!(2)])),
        ),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"id":"urn:a","i#u0000d":"x"}"#,
            Some("urn:a".to_owned()),
            None,
        ),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"a#u0000b"}"#, None, None),
        Case::at_point(r#"{"type":"Point","coordinates":[1,2],"id":"a#udfffb"}"#, None, None),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"id":"urn:##u0000"}"#,
            Some(format!("urn:{}u0000", '\\')),
            None,
        ),
        Case::at_point(
            r#"{"type":"Point","coordinates":[1,2],"id":"urn:#ud83d#ude00"}"#,
            Some(format!("urn:{paired}")),
            None,
        ),
    ]
}

/// A Point beside a valid `bbox` and a string `id`, whose foreign member
/// `deep` nests [`DEEP_NESTING`] arrays.
fn deep_case() -> Case {
    Case::at_point(
        &format!(
            r#"{{"type":"Point","coordinates":[1,2],"bbox":[0.5,1.5,2.5,3.5],"id":"urn:ngsi-ld:Geometry:deep","deep":{}{}}}"#,
            "[".repeat(DEEP_NESTING),
            "]".repeat(DEEP_NESTING)
        ),
        Some("urn:ngsi-ld:Geometry:deep".to_owned()),
        Some(listed(&[json!(0.5), json!(1.5), json!(2.5), json!(3.5)])),
    )
}

async fn the_bbox_and_an_id_a_write_admits_are_kept_and_every_row_reads_back(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let cases = cases();
    let mut entities = Vec::new();
    for (position, case) in cases.iter().enumerate() {
        let entity = insert_entity(database.pool(), &format!("urn:ngsi-ld:Building:member-{position}")).await?;
        insert_encoded_geometry_attribute(database.pool(), entity, footprint, &case.text).await?;
        entities.push(entity);
    }

    database.migrate_to_current().await?;

    let members = read_documents(database.pool(), "current_attributes", "value_geometry_members", "entity_key", None).await?;
    let expected: Vec<Option<Value>> = cases.iter().map(Case::members).collect();
    assert_eq!(members, expected);
    for (case, entity) in cases.iter().zip(entities) {
        let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
        assert_eq!(geometry.form, written_form(case.positions)?, "{}", case.text);
        assert_eq!(geometry.id(), case.id.as_deref(), "{}", case.text);
        assert_eq!(geometry.bbox().is_some(), case.bbox.is_some(), "{}", case.text);
        assert_eq!(geometry.foreign_members(), 0, "{}", case.text);
    }
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(the_bbox_and_an_id_a_write_admits_are_kept_and_every_row_reads_back);

async fn a_foreign_member_nested_past_the_servers_json_depth_converts_and_keeps_the_bbox_and_id(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let case = deep_case();
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:member-deep").await?;
    insert_encoded_geometry_attribute(database.pool(), entity, footprint, &case.text).await?;

    database.migrate_to_current().await?;

    let members = read_documents(database.pool(), "current_attributes", "value_geometry_members", "entity_key", None).await?;
    assert_eq!(members, [case.members()]);
    let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(case.positions)?);
    assert_eq!(geometry.id(), case.id.as_deref());
    assert!(geometry.bbox().is_some(), "the bbox is kept");
    assert_eq!(geometry.foreign_members(), 0, "the deep member is dropped");
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_foreign_member_nested_past_the_servers_json_depth_converts_and_keeps_the_bbox_and_id);
