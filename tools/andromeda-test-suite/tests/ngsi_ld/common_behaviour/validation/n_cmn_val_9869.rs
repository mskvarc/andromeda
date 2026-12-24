//! An answer read with a language filter is written back without its lang.

use andromeda_test_suite::{
    attribute_matcher::{any_attribute, property},
    attribute_member::Member,
    broker,
    entity_matcher::has_attribute,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    problem::answered,
    unchecked_document::from_rendered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{AppendAttributes, BatchUpsert, CreateEntity, CreateOrUpdateTemporalEvolution, MergeEntity, ReplaceEntity, UpdateAttributes},
    },
    model::{Entity, EntityFragment, LanguageMap, LanguageProperty, Lossless, NgsiLdMediaType, RawJson, evolution::TemporalEntity},
    query::language_filter::LanguageFilter,
};

/// What Retrieve Entity with `lang=nl` answers for the label.
const LABEL: &str = r#"{"type": "Property", "value": "noord", "lang": "nl"}"#;

/// Pins: Retrieve Entity with lang=nl of a `LanguageProperty` answers a Property with `lang` "nl"; written back by Create
/// Entity, Replace Entity, Merge Entity, Append Attributes, Update Attributes, Batch Entity Upsert and Create Temporal
/// Evolution, the Property is stored with its value and without a `lang`
/// Clause: 4.15, 4.5.1, 5.6.1, 5.6.2, 5.6.3, 5.6.8, 5.6.11, 5.6.17, 5.6.18
/// Recorded: clause 4.15 has the answer augment the Attribute with "an additional non-reified subproperty lang", so it
/// describes the answer and is no sub-Attribute of what a client writes
#[gtest]
#[tokio::test]
async fn n_cmn_val_9869_an_answer_read_with_a_language_filter_is_written_back_without_its_lang() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let sign_type = namespace.entity_type("Sign")?;
    let source_id = namespace.urn("Sign", "source")?;
    let source = Entity::builder()
        .id(source_id.clone())
        .entity_type(sign_type.clone())
        .language_property(
            "label",
            LanguageProperty::builder(LanguageMap::try_from_pairs([("nl", "noord"), ("en", "north")])?),
        )
        .build()?;
    broker.entities().create(&source).send().await?;
    let picked = json.entities().retrieve(&source_id).lang("nl".parse::<LanguageFilter>()?).send().await?;
    expect_that!(picked.body(), has_attribute("label", property().value("noord").lang("nl")));

    // The model refuses it (member `lang` is not allowed here at label), so `label` is written as text.
    let label: RawJson = LABEL.parse()?;
    let entity = |suffix: &str| -> Result<Entity<_>> { Ok(Entity::builder().id(namespace.urn("Sign", suffix)?).entity_type(sign_type.clone()).build()?) };
    let with_label = |sign: &Entity<_>| UncheckedDocument::from_entity(sign, Lossless::Normalized).set_member("label", &label);
    let mut written = Vec::new();

    let created = entity("created")?;
    let request = broker
        .unchecked(&CreateEntity::builder().entity(&created).build())?
        .document(&with_label(&created));
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    written.push(created.id.clone());

    let replaced = entity("replaced")?;
    broker.entities().create(&replaced).send().await?;
    let replace = ReplaceEntity::builder().entity(&replaced).build();
    let request = broker.unchecked(&replace)?.document(&with_label(&replaced));
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    written.push(replaced.id.clone());

    let fragment = EntityFragment::builder().build()?;
    let label_alone = UncheckedDocument::try_from(fragment.render(Lossless::Normalized))?.set_member("label", &label);
    let changed = |suffix: &str| -> Result<Entity<_>> {
        Ok(Entity::builder()
            .id(namespace.urn("Sign", suffix)?)
            .entity_type(sign_type.clone())
            .property("label", "zuid")
            .build()?)
    };
    let [merged, appended, updated] = [changed("merged")?, changed("appended")?, changed("updated")?];
    for sign in [&merged, &appended, &updated] {
        broker.entities().create(sign).send().await?;
    }
    let requests = [
        broker.unchecked(&MergeEntity::builder().id(&merged.id).fragment(&fragment).build())?,
        broker.unchecked(&AppendAttributes::builder().id(&appended.id).fragment(&fragment).build())?,
        broker.unchecked(&UpdateAttributes::builder().id(&updated.id).fragment(&fragment).build())?,
    ];
    for request in requests {
        expect_that!(&broker.send_unchecked(request.document(&label_alone)).await, answered(StatusCode::NO_CONTENT));
    }
    written.extend([merged.id, appended.id, updated.id]);

    let batched = [entity("batched")?];
    let request = broker
        .unchecked(&BatchUpsert::builder().entities(&batched).build())?
        .documents(&[with_label(&batched[0])]);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    written.extend(batched.iter().map(|sign| sign.id.clone()));

    for id in &written {
        let retrieved = json.entities().retrieve(id).send().await?;
        expect_that!(
            retrieved.body(),
            has_attribute("label", property().value("noord").without(Member::Lang).without_sub_attribute("lang")),
            "{id}"
        );
    }

    let evolution_id = namespace.urn("Sign", "evolution")?;
    let evolution = TemporalEntity::builder().id(evolution_id.clone()).entity_type(sign_type).build()?;
    let dated: RawJson = r#"[{"type": "Property", "value": "noord", "lang": "nl", "observedAt": "2026-01-01T00:00:00Z"}]"#.parse()?;
    let document = from_rendered(&evolution.render(Lossless::Normalized))?.set_member("label", &dated);
    let request = broker
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&evolution).build())?
        .document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let retrieved = json.temporal().retrieve(&evolution_id).send().await?;
    expect_that!(
        retrieved.body(),
        has_evolution(
            "label",
            all!(
                len(eq(1)),
                contains(any_attribute().value("noord").without(Member::Lang).without_sub_attribute("lang"))
            )
        )
    );
    Ok(())
}
