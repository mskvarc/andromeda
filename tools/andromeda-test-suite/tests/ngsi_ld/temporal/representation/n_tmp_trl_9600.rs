//! An attribute that changed its type reads back as one simplified object per type.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted, raw_temporal};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{LanguageMap, LanguageProperty, Property, evolution::TemporalEntity};
use sonic_rs::{Value, json};

/// Pins: a label recorded as the Property north at 08:00 and as the `LanguageProperty` {en: south, nl: zuid} at 09:00,
/// retrieved with `format=temporalValues`, answers a Property object with the `values` pair of north and a
/// `LanguageProperty` object with the `languageMaps` pair of the map, and with lang=nl one Property object with the
/// pairs of north and zuid
/// Clause: 4.5.9, 4.15
/// Recorded: clause 4.5.9 describes the object of a Property and of a `LanguageProperty` each by its own `type` and
/// plural member, and one object names one type
#[gtest]
#[tokio::test]
async fn n_tmp_trl_9600_an_attribute_that_changed_its_type_reads_back_as_one_object_per_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sign_id = namespace.urn("Sign", 1)?;
    let sign_type = namespace.entity_type("Sign")?;
    let named = TemporalEntity::builder()
        .id(sign_id.clone())
        .entity_type(sign_type.clone())
        .property("label", Property::builder("north").observed_at("2026-11-06T08:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&named).send().await?.created()?;
    let names = LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "south"), ("nl", "zuid")])?);
    let translated = TemporalEntity::builder()
        .id(sign_id.clone())
        .entity_type(sign_type)
        .language_property("label", names.observed_at("2026-11-06T09:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&translated).send().await?.updated()?;
    let simplified = [("timerel", "after"), ("timeAt", "2026-11-06T00:00:00Z"), ("format", "temporalValues")];
    let in_dutch = [simplified.as_slice(), &[("lang", "nl")]].concat();
    for (parameters, label) in [
        (
            simplified.as_slice(),
            json!([
                {"type": "Property", "values": [["north", "2026-11-06T08:00:00Z"]]},
                {"type": "LanguageProperty", "languageMaps": [[{"languageMap": {"en": "south", "nl": "zuid"}}, "2026-11-06T09:00:00Z"]]}
            ]),
        ),
        (
            in_dutch.as_slice(),
            json!({"type": "Property", "values": [["north", "2026-11-06T08:00:00Z"], ["zuid", "2026-11-06T09:00:00Z"]]}),
        ),
    ] {
        let answer = raw_temporal::retrieve(&broker, &sign_id, parameters).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{parameters:?}");
        let body: Value = sonic_rs::from_slice(answer.body())?;
        expect_that!(body["label"], eq(&label), "{parameters:?}");
    }
    Ok(())
}
