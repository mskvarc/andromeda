use crate::merged_aggregation::copied_history::{CopiedHistory, copy_history};
use andromeda_ngsi_ld_lexicon::{aggr_method::AggrMethod, identifier::Identifier, temporal_format::TemporalFormat, time_prop::TimeProp};
use andromeda_ngsi_ld_query::{
    entity_selection::EntitySelection,
    temporal::{
        compiled::CompiledTemporalQuery,
        instance_selection::InstanceSelection,
        representation::Representation,
        window::{TemporalWindow, TimeInterval},
    },
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use andromeda_postgresql_query::query_names::QueryNames;
use andromeda_postgresql_seaquery::assert_statement_snapshot;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_postgresql_temporal_query::merged_aggregation::{aggregated_instances, instances_to_merge};
use andromeda_temporal::{merged_parts::LocalPart, value_keys::KeyInstances};
use chrono::{DateTime, Utc};
use sea_query::{Alias, Condition, DynIden, InsertStatement, IntoIden};
use uuid::Uuid;

fn vehicle() -> Identifier {
    "urn:ngsi-ld:Vehicle:1".parse().expect("a valid identifier")
}

fn at(hour: u32) -> DateTime<Utc> {
    format!("2030-01-01T{hour:02}:00:00Z").parse().expect("an instant")
}

/// The aggregation of a morning, of the default instances of an Entity.
fn morning() -> CompiledTemporalQuery {
    CompiledTemporalQuery::builder()
        .entities(EntitySelection::builder().build())
        .window(
            TemporalWindow::builder()
                .timeproperty(TimeProp::Observed)
                .interval(TimeInterval::Between { from: at(6), to: at(12) })
                .build(),
        )
        .instances(
            InstanceSelection::builder()
                .dataset_id_filter(vec!["@none".parse().expect("a dataset selector")])
                .build(),
        )
        .representation(
            Representation::builder()
                .format(TemporalFormat::AggregatedValues)
                .aggr_methods(vec![AggrMethod::TotalCount])
                .sys_attrs(SysAttrsInclusion::Strip)
                .build(),
        )
        .build()
}

/// What is copied of a part of the vehicle standing as `local`, whose rows join
/// the other parts as `joining` admits them, the groups keyed by the attributes
/// `keys` names.
fn copied(snapshot: Option<&DynIden>, local: LocalPart, joining: Joining, keys: &[i32]) -> Option<InsertStatement> {
    let compiled = morning();
    let keys = keys.iter().copied().map(AttributeNameKey::from).collect();
    CopiedHistory::of(local, joining(&compiled, &QueryNames::default()), &compiled, keys)
        .map(|history| copy_history(snapshot, &vehicle(), history, Uuid::from_u128(1)).expect("the copy builds"))
}

/// Which rows of a query join the other parts.
type Joining = fn(&CompiledTemporalQuery, &QueryNames) -> Condition;

/// The live branch's queued entries are copied beside its recorded rows, every
/// relation in the live schema the temporary copies shadow. A part narrowed on
/// its own joins the others with no row of another dataset, which is kept
/// apart.
#[test]
fn a_part_narrowed_on_its_own_joins_with_the_datasets_named() {
    let copy = copied(None, LocalPart::Included, aggregated_instances, &[]).expect("a part is copied");
    assert_statement_snapshot!("copied-history-a-part-narrowed-on-its-own", copy);
}

/// A Snapshot has no queue, and a part narrowed after the merge joins with
/// every row of the window.
#[test]
fn a_part_narrowed_after_the_merge_joins_whole() {
    let snapshot = Alias::new("snap_7").into_iden();
    let copy = copied(Some(&snapshot), LocalPart::Included, instances_to_merge, &[]).expect("a part is copied");
    assert_statement_snapshot!("copied-history-a-part-narrowed-after-the-merge", copy);
}

/// Of the attributes whose value in effect keys the groups, the instance standing
/// as the window opens is copied too, and the deletions that lie in it. Those of
/// the window come once, with the part.
#[test]
fn the_keys_of_the_groups_are_copied_from_before_the_window() {
    let snapshot = Alias::new("snap_7").into_iden();
    let copy = copied(Some(&snapshot), LocalPart::Included, instances_to_merge, &[8]).expect("a part is copied");
    assert_statement_snapshot!("copied-history-the-keys-of-the-groups", copy);
}

/// A part the merged entity leaves out joins with nothing, and keys the groups
/// by what the response does not show.
#[test]
fn a_part_left_out_of_the_entity_keys_the_groups_alone() {
    let snapshot = Alias::new("snap_7").into_iden();
    let copy = copied(Some(&snapshot), LocalPart::KeysAlone(KeyInstances::BeforeTheWindow), aggregated_instances, &[8]).expect("the keys are copied");
    assert_statement_snapshot!("copied-history-a-part-left-out-of-the-entity", copy);
    for (local, keys) in [(LocalPart::KeysAlone(KeyInstances::Every), &[][..]), (LocalPart::Excluded, &[8])] {
        assert!(copied(None, local, aggregated_instances, keys).is_none(), "{local:?}");
    }
}
