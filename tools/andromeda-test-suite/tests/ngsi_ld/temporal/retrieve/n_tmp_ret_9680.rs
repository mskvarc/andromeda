//! A language-filtered evolution keeps the identifier, the system times and the deletion of each instance.

use andromeda_test_suite::{
    attribute_matcher::property,
    attribute_member::Member,
    broker,
    evolution_matcher::has_evolution,
    labelled_rooms::{LABELS, hold_labels},
    namespace::Namespace,
    nth::nth,
    outcome::Done,
    room_readings::Room,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::SystemAttributes},
    model::{AttributeName, NgsiLdMediaType},
    query::{
        language_filter::LanguageFilter,
        temporal_query::{self, TemporalProperty},
    },
};

/// Pins: Retrieve Temporal Evolution with lang=nl and sysAttrs of a Room labelled north and noord, then south and noord,
/// answers each label as a Property with noord, its `instanceId`, its `createdAt` and its `modifiedAt`; and once the
/// label is deleted, with lang=nl over `deletedAt` as a Property with the NGSI-LD Null, lang @none, its `instanceId` and
/// its `deletedAt`
/// Clause: 4.15, 4.5.0, 4.5.7, 4.5.18.2, 4.8, 5.7.3.4
/// Recorded: clause 4.5.18.2 encodes a deleted `LanguageProperty` with the Null under @none, which the filter converts
/// as any other entry
#[gtest]
#[tokio::test]
async fn n_tmp_ret_9680_a_language_filtered_evolution_keeps_the_members_of_each_instance() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    hold_labels(&broker, &room).await?;
    let client = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let dutch: LanguageFilter = "nl".parse()?;
    let labelled = client
        .temporal()
        .retrieve(&room.id)
        .selection(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .lang(dutch.clone())
        .system_attributes(SystemAttributes::Include)
        .send()
        .await?;
    let kept = property()
        .value("noord")
        .lang("nl")
        .with_member(Member::ObservedAt)
        .with_member(Member::InstanceId)
        .with_member(Member::CreatedAt)
        .with_member(Member::ModifiedAt);
    expect_that!(
        labelled.body(),
        has_evolution("label", all!(len(eq(LABELS.len())), nth(0, kept.clone()), nth(1, kept)))
    );
    broker
        .entities()
        .delete_attribute(&room.id, &"label".parse::<AttributeName>()?)
        .send()
        .await?
        .done()?;
    let deleted = client
        .temporal()
        .retrieve(&room.id)
        .selection(temporal_query::default_range().time_property(TemporalProperty::DeletedAt).last_n(1))
        .lang(dutch)
        .send()
        .await?;
    let removal = property()
        .null_value()
        .lang("@none")
        .with_member(Member::InstanceId)
        .with_member(Member::DeletedAt);
    expect_that!(deleted.body(), has_evolution("label", all!(len(eq(1)), nth(0, removal))));
    Ok(())
}
