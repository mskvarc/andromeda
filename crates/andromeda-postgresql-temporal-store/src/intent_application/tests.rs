use crate::{
    intent_application::{
        StepRole,
        application_plan::ApplicationPlan,
        established_evolution::{EstablishedEvolution, EstablishedMemberships},
        intent_source::{EntryReads, IntentSource, reach_statement},
        staged_source::{QueueCheck, StagedSource},
        step_statement::{QueueReading, StepStatement, positioned},
    },
    temporal_entry_record::{
        TemporalIntentRecord,
        tests::{intent, keys, observation, observation_minted_elsewhere, recorded_at},
    },
};
use andromeda_architecture_checks::assert_named_snapshot;
use andromeda_context_commit::{write_id::WriteId, write_record::WriteRecord};
use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, identifier::Identifier, instance_identity::InstanceIdentity, scope::path::ScopePath};
use andromeda_ngsi_ld_model::temporal::TemporalValue;
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_postgresql_seaquery::{
    externally_bound::ExternallyBound,
    statement::AnyStatement,
    statement_arguments::StatementArguments,
    statement_snapshot::laid_out,
};
use andromeda_postgresql_stored_values::{entity_type_name_key::EntityTypeNameKey, temporal_intent_reach::TemporalIntentReach};
use andromeda_temporal::{
    append_intent::{TemporalAppendEntry, TemporalAppendIntent},
    entry_times::EntryTimes,
    scope_entry_kind::ScopeEntryKind,
    scope_observation::ScopeObservation,
};
use chrono::DateTime;
use pretty_assertions::assert_eq;
use sea_query::{Alias, DynIden, Expr, IntoIden, PostgresQueryBuilder, Query};
use sqlx::Execute;
use std::{collections::BTreeSet, sync::LazyLock};

/// The queue rows the drain reads, as every statement names them.
const QUEUED: &str = r#"(SELECT * FROM "temporal_append_intents" WHERE "intent_key" = ANY(ARRAY [3,5])) AS "i""#;

/// The write record every commit statement is built over, so the text of the
/// bound source is the same in every statement.
static COMMIT_RECORD: LazyLock<WriteRecord> = LazyLock::new(|| WriteRecord::restored(WriteId::mint(), recorded_at()));

/// The text a value renders to inline.
fn inlined(value: sea_query::SimpleExpr) -> String {
    Query::select()
        .expr(value)
        .to_owned()
        .to_string(PostgresQueryBuilder)
        .trim_start_matches("SELECT ")
        .to_owned()
}

/// The intents a commit binds, as every statement names them: the intents
/// travel as an external value, the third a bound source supplies after its
/// write identity and instant, which renders as its marker.
fn bound() -> String {
    let write_id = inlined(Expr::val(COMMIT_RECORD.write_id().as_uuid()));
    let recorded_at = inlined(Expr::val(COMMIT_RECORD.recorded_at()));
    format!(
        concat!(
            r#"(SELECT {write_id}::uuid AS "write_id", {recorded_at}::timestamptz AS "recorded_at", "input"."entity_id", "#,
            r#""input"."entity_type_name_keys", "input"."base_ordinal", "input"."entries", "input"."ordinality" AS "intent_key" "#,
            r#"FROM UNNEST({intents}::temporal_intent[]) AS "input") AS "i""#,
        ),
        write_id = write_id,
        recorded_at = recorded_at,
        intents = "\u{0}x2\u{0}",
    )
}

/// The keys of the evolutions the statements are built over.
const CREATED: [i64; 2] = [7, 9];

/// The keys of the evolutions the application created, as a statement names
/// them.
const CREATED_ARRAY: &str = "ARRAY [7,9]";

/// A statement as the text sea-query renders it, its values and the values
/// `arguments` supplies inline.
fn text_of(statement: AnyStatement, arguments: StatementArguments<'_>) -> String {
    ExternallyBound::new(statement, arguments).inline_text()
}

/// The statements of an application over `source` in the branch `schema`, in
/// order, built over the created keys [`CREATED`].
fn steps_over(source: &IntentSource<'_>, schema: Option<&DynIden>) -> Vec<(StepRole, String)> {
    steps_with_reads(source, schema).into_iter().map(|(role, _, sql)| (role, sql)).collect()
}

/// The statements of an application over `source` in the branch `schema`, in
/// order, each with the entries it reads.
fn steps_with_reads(source: &IntentSource<'_>, schema: Option<&DynIden>) -> Vec<(StepRole, EntryReads, String)> {
    ApplicationPlan::of(source)
        .steps()
        .into_iter()
        .map(|step| {
            let mut arguments = StatementArguments::default();
            let staged = StagedSource::new(source, step.reads, &CREATED, QueueCheck::Unchecked, &mut arguments);
            let statement = step.statement.built(&staged, schema).expect("every statement builds");
            (step.role, step.reads, text_of(statement, arguments))
        })
        .collect()
}

/// The queued intents 3 and 5, every need met.
fn drain() -> IntentSource<'static> {
    IntentSource::Queued {
        keys: &[3, 5],
        reach: TemporalIntentReach::ALL.to_vec(),
    }
}

/// The statements of an application over the queued intents 3 and 5.
fn rendered_steps() -> Vec<(StepRole, String)> {
    steps_over(&drain(), None)
}

/// The statements of a commit recording no intent, in the live branch.
fn commit_steps() -> Vec<(StepRole, String)> {
    steps_over(
        &IntentSource::Bound {
            record: &COMMIT_RECORD,
            intents: &[],
            established: &[],
        },
        None,
    )
}

/// The statement among `steps` that writes into `table`: one inserting into
/// it, or a `WITH` query inserting into it.
fn writing_in(steps: Vec<(StepRole, String)>, table: &str) -> String {
    let prefix = format!(r#"INSERT INTO "{table}""#);
    let inserting = format!(") {prefix}");
    steps
        .into_iter()
        .map(|(_, sql)| sql)
        .find(|sql| sql.starts_with(&prefix) || sql.contains(&inserting))
        .unwrap_or_else(|| panic!("no statement writes {table}"))
}

/// The statement of the drain that writes into `table`.
fn writing(table: &str) -> String {
    writing_in(rendered_steps(), table)
}

/// The head of the statement recording the attribute entries.
const RECORDING: &str = r#"WITH "recorded" AS "#;

/// The statement of the drain recording its attribute entries.
fn recording() -> String {
    writing("attribute_history")
}

/// The common table `sql` names `name`, closed and laid out.
fn cte_text(sql: &str, name: &str) -> String {
    laid_out(&format!("{})", common_table(sql, name)))
}

/// The statement `statement` over `source` in the branch `schema` names, as
/// the driver receives it, laid out.
fn step_text(source: &IntentSource<'_>, schema: Option<&DynIden>, statement: StepStatement) -> String {
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(source, EntryReads::Everything, &CREATED, QueueCheck::Unchecked, &mut arguments);
    let built = statement.built(&staged, schema).expect("the statement builds");
    let query = ExternallyBound::new(positioned(built), arguments).into_query();
    laid_out(query.sql().as_str())
}

/// The statement `statement` over `source` in the live branch, guarded
/// against the queue, as the driver receives it, laid out.
fn guarded_step_text(source: &IntentSource<'_>, statement: StepStatement) -> String {
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(source, EntryReads::Everything, &CREATED, QueueCheck::Guarded, &mut arguments);
    let built = statement.built(&staged, None).expect("the statement builds");
    let query = ExternallyBound::new(positioned(built), arguments).into_query();
    laid_out(query.sql().as_str())
}

/// The statement of the drain that writes the Temporal Evolutions of the
/// Entities intents state types for.
fn evolving() -> String {
    rendered_steps()
        .into_iter()
        .map(|(_, sql)| sql)
        .find(|sql| sql.starts_with(r#"WITH "evolved""#))
        .expect("an evolution statement")
}

/// The types an evolution gained, as the evolution statement reads them.
const GAINED_TYPES: &str = r#"ARRAY (SELECT "gt" FROM UNNEST("evolved"."new_types") AS "gt" WHERE NOT "gt" = ANY("evolved"."old_types"))"#;

/// The head of the query of the evolution statement, which returns the
/// evolutions it created or gave a type.
const EVOLVED_ROWS: &str = r#") SELECT "evolved"."entity_key", "evolved"."created", "#;

/// The query `sql` names `name` in its `WITH` clause, up to the query that
/// follows it.
fn common_table<'s>(sql: &'s str, name: &str) -> &'s str {
    let start = sql.find(&format!(r#""{name}" "#)).unwrap_or_else(|| panic!("no {name} in {sql}"));
    let rest = &sql[start..];
    let end = [") , ", ") INSERT ", EVOLVED_ROWS]
        .iter()
        .filter_map(|follower| rest.find(follower))
        .min()
        .unwrap_or_else(|| panic!("{name} ends nowhere in {sql}"));
    &rest[..end]
}

/// The position of the drain's step in `role`.
fn role_position(role: StepRole) -> usize {
    rendered_steps()
        .iter()
        .position(|(step, _)| *step == role)
        .unwrap_or_else(|| panic!("no step in {role:?}"))
}

/// The statement of the drain's step in `role`.
fn in_role(role: StepRole) -> String {
    rendered_steps()
        .into_iter()
        .find(|(step, _)| *step == role)
        .map_or_else(|| panic!("no step in {role:?}"), |(_, sql)| sql)
}

/// The position of the first statement whose text starts with `prefix`.
fn position(prefix: &str) -> usize {
    rendered_steps()
        .iter()
        .position(|(_, sql)| sql.starts_with(prefix))
        .unwrap_or_else(|| panic!("no statement starts with {prefix}"))
}

/// The record `intent` is bound as.
fn record_of(intent: &TemporalAppendIntent) -> TemporalIntentRecord {
    TemporalIntentRecord::of(intent, &keys(intent)).expect("the intent is storable")
}

/// Which needs a commit binding `intents` meets, in registry order.
fn needs_met(intents: &[TemporalIntentRecord]) -> Vec<bool> {
    let record = WriteRecord::restored(WriteId::mint(), recorded_at());
    let source = IntentSource::Bound {
        record: &record,
        intents,
        established: &[],
    };
    TemporalIntentReach::ALL.iter().map(|need| source.may_meet(*need)).collect()
}

/// The fields of the entry under `e` that `sql` reads, its position aside:
/// the unnest numbers every entry whatever the bound form holds.
fn entry_fields_read(sql: &str) -> BTreeSet<&str> {
    sql.match_indices(r#""e"."#)
        .filter_map(|(at, marker)| sql[at + marker.len()..].strip_prefix('"'))
        .filter_map(|rest| rest.split('"').next())
        .filter(|field| *field != "ordinality")
        .collect()
}

/// The end of the default instance of `speed`.
fn tombstone() -> TemporalAppendEntry {
    TemporalAppendEntry::Tombstone {
        attribute_name: "https://example.com/speed".parse().expect("an attribute name"),
        dataset_id: None,
        attribute_type: AttributeType::Property,
        instance: InstanceIdentity::generate(),
    }
}

#[test]
fn the_application_reads_the_entries_from_the_queue_rows_it_holds() {
    let history = writing("attribute_history");
    assert!(
        history.contains(&format!(r#"FROM {}, UNNEST("i"."entries") AS "e""#, reading_entries(QUEUED))),
        "{history}"
    );
    for (_, sql) in rendered_steps() {
        assert!(
            sql.contains(QUEUED) || sql.contains(&reading_entries(QUEUED)),
            "every statement reads the claimed rows: {sql}"
        );
        assert!(!sql.contains("payload") && !sql.contains("::json"), "{sql}");
    }
}

/// The source relation `relation` names under `i`, as the Scope judgement
/// reads it again under `sj`.
fn earlier(relation: &str) -> String {
    relation.replace(r#"AS "i""#, r#"AS "sj""#)
}

/// The source relation `relation` names under `i`, as the evolution upsert
/// reads it again under `si` for the types its intents state.
fn stating(relation: &str) -> String {
    relation.replace(r#"AS "i""#, r#"AS "si""#)
}

/// The first intent stating types for its Entity, as a queued source relation
/// reading entries numbers it beside each intent.
const QUEUED_FIRST_TYPED: &str =
    r#"MIN((CASE WHEN (cardinality("entity_type_name_keys") > 0) THEN "intent_key" END)) OVER ( PARTITION BY "entity_id" ) AS "first_typed_intent""#;

/// The first intent stating types for its Entity, as a bound source relation
/// reading entries numbers it beside each intent.
const BOUND_FIRST_TYPED: &str = concat!(
    r#"MIN((CASE WHEN (cardinality("input"."entity_type_name_keys") > 0) THEN "input"."ordinality" END)) "#,
    r#"OVER ( PARTITION BY "input"."entity_id" ) AS "first_typed_intent""#
);

/// The source relation `relation` names under `i`, as a statement reading
/// the entries reads it: each intent beside the first intent of its Entity
/// stating types, numbered once over the whole source.
fn reading_entries(relation: &str) -> String {
    relation
        .replacen("(SELECT * FROM", &format!("(SELECT *, {QUEUED_FIRST_TYPED} FROM"), 1)
        .replacen(
            r#""input"."ordinality" AS "intent_key" FROM"#,
            &format!(r#""input"."ordinality" AS "intent_key", {BOUND_FIRST_TYPED} FROM"#),
            1,
        )
}

#[test]
fn the_commit_and_the_drain_render_one_statement_shape() {
    let drain: Vec<(StepRole, String)> = rendered_steps()
        .into_iter()
        .map(|(role, sql)| {
            (
                role,
                sql.replace(QUEUED, "<source>")
                    .replace(&earlier(QUEUED), "<source>")
                    .replace(&stating(QUEUED), "<source>")
                    .replace(&reading_entries(QUEUED), "<source>"),
            )
        })
        .collect();
    let bound = bound();
    let commit: Vec<(StepRole, String)> = commit_steps()
        .into_iter()
        .map(|(role, sql)| {
            (
                role,
                sql.replace(&bound, "<source>")
                    .replace(&earlier(&bound), "<source>")
                    .replace(&stating(&bound), "<source>")
                    .replace(&reading_entries(&bound), "<source>"),
            )
        })
        .collect();
    assert_eq!(drain, commit);
    assert!(drain.iter().all(|(_, sql)| sql.contains("<source>")), "{drain:?}");
}

#[test]
fn a_commit_binds_its_intents_as_one_typed_array() {
    let bound = bound();
    for (_, sql) in commit_steps() {
        assert!(sql.contains(&bound) || sql.contains(&reading_entries(&bound)), "{sql}");
        assert_eq!(
            sql.matches("::temporal_intent[]").count(),
            sql.matches(&bound).count()
                + sql.matches(&earlier(&bound)).count()
                + sql.matches(&stating(&bound)).count()
                + sql.matches(&reading_entries(&bound)).count(),
            "{sql}"
        );
        assert!(!sql.contains("temporal_append_intents"), "{sql}");
    }
}

/// The Scope insert of the drain.
fn scope_insert() -> String {
    writing("scope_history")
}

/// Clause 4.18: an assertion of the Scope already in force sets nothing, so
/// it is inserted only when the state at the newest event at or before its
/// write differs on the `recorded_at` or the `observed_at` axis; the other
/// two axes order every event as `recorded_at` does.
#[test]
fn an_assertion_is_inserted_only_when_either_head_differs() {
    let sql = scope_insert();
    for axis in ["recorded_at", "observed_at"] {
        assert!(
            sql.contains(&format!(r#"WHERE "sah"."{axis}" <= "i"."recorded_at" ORDER BY "sah"."{axis}" DESC LIMIT 1"#)),
            "{axis}: {sql}"
        );
    }
    assert!(
        sql.contains(r#"FROM "scope_history" AS "sr" WHERE "sr"."entity_key" = "te"."entity_key""#),
        "{sql}"
    );
    assert!(
        sql.contains(r#"FROM UNNEST("i"."entries") AS "sa" WHERE "sa"."entry_kind" = 4 ORDER BY ("sa"."verbatim_scope_path") COLLATE "C" ASC"#),
        "{sql}"
    );
    assert_eq!(sql.matches(r#"COLLATE "C") = ((ARRAY ("#).count(), 2, "{sql}");
}

/// A change of Scope, a reified instance and a removal are events whatever
/// the history holds: only the assertion kind is judged.
#[test]
fn a_change_an_instance_and_a_removal_are_inserted_unconditionally() {
    let sql = scope_insert();
    assert!(sql.contains(r#""e"."entry_kind" IN (3, 4)"#), "{sql}");
    assert!(sql.contains(r#"("e"."entry_kind" <> 4 OR "#), "{sql}");
}

/// The statement cannot see the rows it inserts, so an assertion is judged
/// against the Scope entries of its Entity's intents before its own in the
/// batch as well as the recorded events: one equal to the Scope an earlier
/// entry of the batch set is dropped, and one an earlier entry changed is
/// recorded.
#[test]
fn an_assertion_is_judged_against_the_earlier_scope_entries_of_its_entity_in_the_batch() {
    let sql = scope_insert();
    assert!(
        sql.contains(&format!(
            r#"UNION ALL (SELECT "sj"."recorded_at" AS "recorded_at", "se"."observed_at" AS "observed_at", "se"."verbatim_scope_path" AS "verbatim_scope_path" FROM {}, UNNEST("sj"."entries") AS "se" WHERE "sj"."entity_id" = "i"."entity_id" AND "sj"."intent_key" < "i"."intent_key" AND "se"."entry_kind" IN (3, 4))"#,
            earlier(QUEUED)
        )),
        "{sql}"
    );
}

/// Both heads read the recorded events and the earlier entries of the batch
/// together, so the first assertion of an Entity in a batch is judged against
/// the recorded heads alone.
#[test]
fn the_first_assertion_of_an_entity_in_the_batch_is_judged_against_both_heads() {
    let sql = scope_insert();
    let union = r#"FROM "scope_history" AS "sr" WHERE "sr"."entity_key" = "te"."entity_key" UNION ALL"#;
    assert_eq!(sql.matches(union).count(), 4, "two reads of each of two axes: {sql}");
}

/// No application runs while an earlier intent of one of its Entities is
/// queued outside its source, so every entry an assertion is judged against is
/// recorded or in the source, and no source reads the queue to judge one.
#[test]
fn an_assertion_is_judged_without_reading_the_queue_in_any_source() {
    let drain = scope_insert();
    assert!(!drain.contains(r#""temporal_append_intents" AS "sq""#), "{drain}");
    let commit = writing_in(commit_steps(), "scope_history");
    assert!(!commit.contains("temporal_append_intents"), "{commit}");
    let record = WriteRecord::restored(WriteId::mint(), recorded_at());
    let schema = Alias::new("snap_1").into_iden();
    let snapshot = writing_in(
        steps_over(
            &IntentSource::Bound {
                record: &record,
                intents: &[],
                established: &[],
            },
            Some(&schema),
        ),
        r#"snap_1"."scope_history"#,
    );
    assert!(!snapshot.contains("temporal_append_intents"), "{snapshot}");
}

/// Clause 5.6.16 deletes a Temporal Evolution on its own, so the end of an
/// instance a commit records can reach an Entity that has none, and is
/// recorded nowhere: the drain's join decides it.
#[test]
fn a_native_deletion_of_an_entity_without_evolution_records_nothing() {
    for table in ["attribute_history", "scope_history"] {
        let sql = writing_in(commit_steps(), table);
        assert!(sql.contains(r#""entities" AS "te""#), "{sql}");
        assert!(sql.contains(r#""te"."id" = "i"."entity_id""#), "{sql}");
    }
}

/// A Snapshot branch records its history in its own relations; the queue
/// belongs to the tenant.
#[test]
fn a_commit_to_a_snapshot_branch_records_in_its_schema() {
    let record = WriteRecord::restored(WriteId::mint(), recorded_at());
    let schema = Alias::new("snap_7").into_iden();
    let steps = steps_over(
        &IntentSource::Bound {
            record: &record,
            intents: &[],
            established: &[],
        },
        Some(&schema),
    );
    for table in [
        "entities",
        "temporal_attribute_streams",
        "attribute_history",
        "attribute_history_instance_claims",
        "scope_history",
    ] {
        assert!(
            steps.iter().any(|(_, sql)| sql.contains(&format!(r#""snap_7"."{table}""#))),
            "{table}: {steps:?}"
        );
    }
}

/// A statement no entry of a commit reaches is not run: a typed observation
/// of an instance the broker named needs no claim and no Scope row. One whose
/// write supplied the `instanceId` does, in the form the broker mints as well.
#[test]
fn a_commit_runs_only_the_statements_its_entries_reach() {
    let typed = record_of(&intent(vec![observation(
        TemporalValue::Number {
            number: JsonNumber::from(42),
            datatype: None,
        },
        InstanceIdentity::generate(),
        None,
    )]));
    assert_eq!(needs_met(&[typed]), [true, false, true, false, false, false]);

    let copied = record_of(&intent(vec![observation_minted_elsewhere()]));
    assert_eq!(needs_met(&[copied]), [true, false, true, true, false, false]);

    let claimed = record_of(&intent(vec![observation(
        TemporalValue::Number {
            number: JsonNumber::from(42),
            datatype: None,
        },
        InstanceIdentity::Verbatim("urn:x".parse().expect("an instance identifier")),
        None,
    )]));
    let scoped = record_of(&intent(vec![TemporalAppendEntry::Scope {
        observation: ScopeObservation::Path("/Madrid".parse::<ScopePath>().expect("a scope path")),
        kind: ScopeEntryKind::Event,
        observed_at: None,
        times: EntryTimes::at(DateTime::UNIX_EPOCH),
    }]));
    assert_eq!(needs_met(&[claimed, scoped]), [true, false, true, true, true, false]);
}

/// An intent stating no type observes, and is checked against its
/// evolution, unless every entry it holds ends an instance.
#[test]
fn only_an_untyped_intent_that_observes_reaches_the_pre_check() {
    let untyped = |entries: Vec<TemporalAppendEntry>| {
        let mut untyped = intent(entries);
        untyped.entity_types.clear();
        record_of(&untyped)
    };
    assert_eq!(needs_met(&[untyped(vec![tombstone()])])[1], false);
    assert_eq!(needs_met(&[untyped(Vec::new())])[1], true);
    let observing = untyped(vec![
        tombstone(),
        observation(
            TemporalValue::Number {
                number: JsonNumber::from(1),
                datatype: None,
            },
            InstanceIdentity::generate(),
            None,
        ),
    ]);
    assert_eq!(needs_met(&[observing])[1], true);
}

/// The drain runs the statements its claimed intents reach, as their flags
/// say, and nothing else.
#[test]
fn a_queued_source_runs_the_statements_its_claimed_intents_reach() {
    let reach = vec![TemporalIntentReach::TypedIntent, TemporalIntentReach::AttributeEntry];
    let source = IntentSource::Queued { keys: &[1], reach };
    let met: Vec<bool> = TemporalIntentReach::ALL.iter().map(|need| source.may_meet(*need)).collect();
    assert_eq!(met, [true, false, true, false, false, false]);
}

/// The reach of a claimed batch comes from the rows' `entry_needs`, each
/// code once, and never from the entries.
#[test]
fn the_reach_of_claimed_intents_is_read_without_their_entries() {
    let sql = reach_statement(&[3, 5]).to_string(PostgresQueryBuilder);
    assert_eq!(
        sql,
        r#"SELECT DISTINCT UNNEST("entry_needs") FROM "temporal_append_intents" WHERE "intent_key" = ANY(ARRAY [3,5])"#
    );
}

/// A bound source sends each statement only the entry fields it reads, so a
/// statement declared to read less must read no more.
#[test]
fn each_statement_reads_no_entry_field_beyond_what_it_is_bound() {
    let identity = BTreeSet::from([
        "entry_kind",
        "value_kind",
        "attribute_name_key",
        "dataset_key",
        "generated_instance_id",
        "verbatim_instance_id",
    ]);
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &[],
        established: &[],
    };
    let instants = identity
        .iter()
        .copied()
        .chain(["observed_at", "created_at", "modified_at", "deleted_at"])
        .collect::<BTreeSet<_>>();
    for (_, reads, sql) in steps_with_reads(&source, None) {
        let read = entry_fields_read(&sql);
        match reads {
            EntryReads::Identities => assert!(read.is_subset(&identity), "{read:?} in {sql}"),
            EntryReads::IdentitiesAndInstants => assert!(read.is_subset(&instants), "{read:?} in {sql}"),
            EntryReads::Everything => assert!(!read.is_empty(), "{sql}"),
        }
    }
}

/// The server decodes every value a statement is sent, so of the statements
/// a write that supplies an `instanceId` and a Scope entry runs, the
/// recording alone is sent the entries' values: it inserts the streams their
/// grains lack and records the Scope rows beside the history.
#[test]
fn only_the_recording_is_sent_the_values_of_the_entries() {
    let claimed = record_of(&intent(vec![
        observation(
            TemporalValue::Number {
                number: JsonNumber::from(42),
                datatype: None,
            },
            InstanceIdentity::Verbatim("urn:x".parse().expect("an instance identifier")),
            None,
        ),
        TemporalAppendEntry::Scope {
            observation: ScopeObservation::Path("/Madrid".parse::<ScopePath>().expect("a scope path")),
            kind: ScopeEntryKind::Event,
            observed_at: None,
            times: EntryTimes::at(DateTime::UNIX_EPOCH),
        },
    ]));
    let intents = [claimed];
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &[],
    };
    let plan = ApplicationPlan::of(&source);
    assert_eq!(plan, ApplicationPlan::Sequenced);
    let sent_values: Vec<StepRole> = plan
        .steps()
        .into_iter()
        .filter(|step| step.runs_for(&source, &ContextTarget::Live) && step.reads == EntryReads::Everything)
        .map(|step| step.role)
        .collect();
    assert_eq!(sent_values, [StepRole::Write]);
    let recording = writing_in(steps_over(&source, None), "attribute_history");
    assert!(
        recording.contains(r#""created_streams" AS (INSERT INTO "temporal_attribute_streams""#),
        "{recording}"
    );
    assert!(recording.contains(r#""recorded_scope" AS (INSERT INTO "scope_history""#), "{recording}");
}

/// An evolution statement that reads no entry, because every evolution of
/// the commit was established by its entity writes, is sent no intent.
#[test]
fn an_evolution_statement_over_established_evolutions_alone_is_sent_no_intent() {
    let intents = [vehicle_intent(1), vehicle_intent(3)];
    let established = established();
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &established,
    };
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(&source, EntryReads::IdentitiesAndInstants, &CREATED, QueueCheck::Unchecked, &mut arguments);
    let built = StepStatement::EvolutionsAndMemberships.built(&staged, None).expect("the statement builds");
    let query = ExternallyBound::new(positioned(built), arguments).into_query();
    let sql = query.sql();
    assert!(!sql.as_str().contains("temporal_intent"), "{}", sql.as_str());
}

/// The light form a bound source sends keeps what the statements reading it
/// read, and drops every value.
#[test]
fn a_bound_identity_drops_every_value() {
    let full = record_of(&intent(vec![observation(
        TemporalValue::Number {
            number: JsonNumber::from(42),
            datatype: None,
        },
        InstanceIdentity::Verbatim("urn:x".parse().expect("an instance identifier")),
        None,
    )]));
    let identities = full.identities();
    assert_eq!(
        (&identities.entity_id, &identities.entity_type_name_keys, identities.base_ordinal),
        (&full.entity_id, &full.entity_type_name_keys, full.base_ordinal)
    );
    assert_eq!(
        identities.entry_needs,
        [
            TemporalIntentReach::TypedIntent,
            TemporalIntentReach::AttributeEntry,
            TemporalIntentReach::VerbatimInstance
        ]
        .map(TemporalIntentReach::code)
    );
    let ([identity], [entry]) = (identities.entries.as_slice(), full.entries.as_slice()) else {
        panic!("one entry each: {identities:?}");
    };
    assert_eq!(
        (identity.entry_kind, identity.attribute_name_key, &identity.dataset_key, identity.value_kind),
        (entry.entry_kind, entry.attribute_name_key, &entry.dataset_key, entry.value_kind)
    );
    assert_eq!(
        (&identity.verbatim_instance_id, identity.generated_instance_id),
        (&entry.verbatim_instance_id, entry.generated_instance_id)
    );
    assert!(
        entry.value_number.is_some() && entry.observed_at.is_some(),
        "the fixture carries a value and an instant"
    );
    assert!(identity.value_number.is_none() && identity.observed_at.is_none() && identity.created_at.is_none() && identity.sub_attributes.is_none());
    let timed = full.identities_and_instants();
    let [timed] = timed.entries.as_slice() else {
        panic!("one entry: {timed:?}");
    };
    assert_eq!(
        (timed.observed_at, timed.created_at, timed.modified_at, timed.deleted_at),
        (entry.observed_at, entry.created_at, entry.modified_at, entry.deleted_at)
    );
    assert_eq!(
        (timed.entry_kind, timed.attribute_name_key, &timed.dataset_key),
        (entry.entry_kind, entry.attribute_name_key, &entry.dataset_key)
    );
    assert!(timed.value_number.is_none() && timed.sub_attributes.is_none() && timed.value_object.is_none());
}

/// The evolutions are written before the statement recording the history
/// that extends them, which inserts the streams the history lacks itself.
#[test]
fn missing_evolutions_are_created_before_the_history_and_its_streams() {
    let evolutions = position(r#"WITH "evolved""#);
    let history = position(RECORDING);
    let scopes = position(r#"INSERT INTO "scope_history""#);
    assert!(evolutions < history && evolutions < scopes, "{:?}", rendered_steps());
    assert!(!evolving().contains(r#""temporal_attribute_streams""#), "{}", evolving());
    assert!(
        recording().contains(r#""created_streams" AS (INSERT INTO "temporal_attribute_streams""#),
        "{}",
        recording()
    );
    assert!(role_position(StepRole::Replace) < history, "the replaced instance goes first");
    assert!(position(r#"INSERT INTO "attribute_history_instance_claims""#) < history);
}

/// Every instant an attribute entry records, on each clause 4.11 axis, stays
/// at or before its Evolution's horizon, which is raised once per Evolution
/// from the latest instant each recorded row holds, and only where it would
/// move.
#[test]
fn the_horizon_of_every_recorded_evolution_covers_the_instants_its_entries_record() {
    assert_named_snapshot!(
        "intent-application-the-horizon-of-every-recorded-evolution-covers-the-instants-its-entries-record",
        cte_text(&recording(), "raised_horizons")
    );
}

/// A source may hold several intents of one Entity, and a conflict action
/// changes a row once per statement, so the evolution is written in one row
/// carrying every type the Entity's intents state, at the instant of its
/// latest typed intent.
#[test]
fn one_row_of_an_entity_carries_every_type_its_intents_state() {
    let evolving = evolving();
    let evolutions = common_table(&evolving, "evolved");
    assert!(evolutions.contains(r#"AS (INSERT INTO "entities""#), "{evolutions}");
    assert!(evolutions.contains(r#"SELECT DISTINCT ON ("i"."entity_id")"#), "{evolutions}");
    assert!(evolutions.contains(r#"ORDER BY "i"."entity_id" ASC, "i"."intent_key" DESC"#), "{evolutions}");
    assert!(evolutions.contains(r#"cardinality("i"."entity_type_name_keys") > 0"#), "{evolutions}");
    assert!(
        evolutions.contains(r#""i"."recorded_at", "stated_types"."entity_type_name_keys", MAX("#),
        "{evolutions}"
    );
    assert!(
        evolutions
            .contains(r#"(SELECT "si"."entity_id" AS "id", "si"."entity_type_name_keys" AS "entity_type_name_keys", "si"."intent_key" AS "list_rank" FROM"#),
        "{evolutions}"
    );
    assert!(
        evolutions.contains(r#"AS "stated_types" WHERE "stated_types"."id" = "i"."entity_id""#),
        "{evolutions}"
    );
}

/// An evolution the upsert creates is minted with the horizon the attribute
/// entries of its Entity's intents reach, each intent reading its own entries,
/// so the raise after the history leaves the new row as it is. The conflict
/// action leaves a stored horizon to that raise.
#[test]
fn a_created_evolution_is_minted_with_the_horizon_its_attribute_entries_reach() {
    let evolving = evolving();
    let evolutions = common_table(&evolving, "evolved");
    assert!(
        evolutions.contains(
            r#"INSERT INTO "entities" ("id", "evolution_created_at", "evolution_modified_at", "evolution_type_name_keys", "evolution_active_until")"#
        ),
        "{evolutions}"
    );
    assert!(
        evolutions.contains(concat!(
            r#"MAX(date_trunc('hour', (SELECT MAX(GREATEST("e"."observed_at", "e"."created_at", "e"."modified_at", "e"."deleted_at")) "#,
            r#"FROM UNNEST("i"."entries") AS "e" WHERE "e"."entry_kind" IN (1, 2)), 'UTC') + (make_interval(secs => 3600))) "#,
            r#"OVER ( PARTITION BY "i"."entity_id" )"#
        )),
        "{evolutions}"
    );
    assert!(!evolutions.contains(r#""evolution_active_until" = "#), "{evolutions}");
}

/// Clause 4.8 makes `modifiedAt` the instant of the last modification, so an
/// application stamped before the stored evolution leaves it where it is, and
/// `createdAt` the instant the Evolution began, which an identity row holding
/// a current state alone takes from the application.
#[test]
fn an_evolutions_modification_instant_never_moves_back() {
    let evolving = evolving();
    let evolutions = common_table(&evolving, "evolved");
    assert!(
        evolutions.contains(concat!(
            r#"DO UPDATE SET "evolution_created_at" = COALESCE("entities"."evolution_created_at", "excluded"."evolution_created_at"), "#,
            r#""evolution_modified_at" = GREATEST("entities"."evolution_modified_at", "excluded"."evolution_modified_at")"#
        )),
        "{evolutions}"
    );
    assert!(!evolutions.contains(r#" "created_at" ="#), "the current state is left alone: {evolutions}");
}

/// The evolution statement of an application over `source`, as the driver
/// receives it, laid out.
fn evolution_text(source: &IntentSource<'_>) -> String {
    step_text(source, None, StepStatement::EvolutionsAndMemberships)
}

/// Clauses 5.6.11.4 and 5.6.12.4 add the types a write states that the
/// evolution lacks to its list, and the conflict action reads the list as the
/// last committed writer left it, so a concurrent writer's types are kept.
/// The upsert returns the types each evolution had and has from its own
/// images: the replaced row is the one it found after waiting on a concurrent
/// writer, which the statement's snapshot may predate. Clause 4.17 selects on
/// membership, so an evolution the statement created lands a membership row
/// for every type, and an updated one for each type its old types lacked.
#[test]
fn a_drain_evolves_every_typed_entity_and_lands_the_memberships_its_types_gained() {
    assert_named_snapshot!(
        "intent-application-a-drain-evolves-every-typed-entity-and-lands-the-memberships-its-types-gained",
        evolution_text(&drain())
    );
}

/// No operation removes a type from an evolution, so the statement deletes no
/// membership row: one it could not see in its snapshot, a concurrent
/// writer's, is never left without its type.
#[test]
fn an_evolution_never_drops_a_membership_row() {
    let evolving = evolving();
    assert!(!evolving.contains("dropped_members"), "{evolving}");
    assert!(!evolving.contains(r#"DELETE FROM "entity_type_members""#), "{evolving}");
}

/// A Snapshot records its Temporal Evolutions in its own schema, memberships
/// included.
#[test]
fn a_snapshot_moves_its_memberships_in_its_own_schema() {
    let schema = Alias::new("snap_4").into_iden();
    let evolving = steps_over(
        &IntentSource::Queued {
            keys: &[3, 5],
            reach: TemporalIntentReach::ALL.to_vec(),
        },
        Some(&schema),
    )
    .into_iter()
    .map(|(_, sql)| sql)
    .find(|sql| sql.starts_with(r#"WITH "evolved""#))
    .expect("an evolution statement");
    assert!(evolving.contains(r#"INSERT INTO "snap_4"."entity_type_members""#), "{evolving}");
}

/// The intent of `urn:ngsi-ld:Vehicle:{index}`, a Vehicle, carrying no entry.
fn vehicle_intent(index: u8) -> TemporalIntentRecord {
    let mut typed = intent(Vec::new());
    typed.entity_id = format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier");
    record_of(&typed)
}

/// The Vehicle `urn:ngsi-ld:Vehicle:{index}`.
fn vehicle(index: u8) -> Identifier {
    format!("urn:ngsi-ld:Vehicle:{index}").parse().expect("a valid identifier")
}

/// The evolution a create minted for the Vehicle 1, and the one an update
/// merged into the Vehicle 3, which held the type 7.
fn established() -> [EstablishedEvolution; 2] {
    [
        EstablishedEvolution {
            id: vehicle(1),
            held_type_keys: None,
            memberships: EstablishedMemberships::Landed,
        },
        EstablishedEvolution {
            id: vehicle(3),
            held_type_keys: Some(vec![EntityTypeNameKey::from(7)]),
            memberships: EstablishedMemberships::Owed,
        },
    ]
}

/// The evolution statement of a commit recording the intents of the Vehicles
/// `indices`, whose entity writes established [`established`].
fn established_evolving(indices: &[u8]) -> String {
    let intents: Vec<TemporalIntentRecord> = indices.iter().map(|index| vehicle_intent(*index)).collect();
    let established = established();
    evolution_text(&IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &established,
    })
}

/// A drain and a commit establishing nothing keep the one plain statement,
/// so only a commit whose entity writes wrote an evolution runs another
/// shape.
#[test]
fn a_source_establishing_no_evolution_keeps_the_plain_evolution_statement() {
    for steps in [rendered_steps(), commit_steps()] {
        let evolving = steps
            .into_iter()
            .map(|(_, sql)| sql)
            .find(|sql| sql.contains(r#"INSERT INTO "entities""#))
            .expect("an evolution statement");
        assert!(evolving.starts_with(r#"WITH "evolved""#), "{evolving}");
        assert!(!evolving.contains("upserted"), "{evolving}");
        assert!(!evolving.contains(r#""est""#), "{evolving}");
    }
}

/// The entity write left an established evolution's row as the upsert
/// would, so the upsert proposes only the other Entities and the row keeps
/// one version. `evolved` reads an established evolution from its identity
/// row as the write left it, created where the write found none, beside the
/// types the write answered it held, so its streams are inserted and counted
/// as an upserted one's would be. A create landed its memberships on both
/// sides and an update none, so the memberships of the gained types are
/// landed for the upserted evolutions and the merged ones alone.
#[test]
fn a_commit_upserts_the_evolutions_its_entity_writes_left_and_reads_the_others() {
    assert_named_snapshot!(
        "intent-application-a-commit-upserts-the-evolutions-its-entity-writes-left-and-reads-the-others",
        established_evolving(&[1, 2, 3])
    );
}

/// A commit whose entity writes established every evolution its intents
/// state types for proposes nothing, so it runs no upsert at all.
#[test]
fn a_commit_establishing_every_evolution_runs_no_upsert() {
    let evolving = established_evolving(&[1, 3]);
    assert!(!evolving.contains(r#"INSERT INTO "entities""#), "{evolving}");
    assert_named_snapshot!("intent-application-a-commit-establishing-every-evolution-runs-no-upsert", evolving);
}

#[test]
fn entries_are_numbered_from_the_base_ordinal() {
    for table in ["attribute_history", "scope_history"] {
        let sql = writing(table);
        assert!(sql.contains(r#""i"."base_ordinal" + ("e"."ordinality" - 1)"#), "{sql}");
    }
}

/// Clause 5.6.16 deletes a Temporal Evolution on its own, so the end of an
/// instance can reach an Entity that has none, and is recorded nowhere.
#[test]
fn a_deletion_of_an_entity_without_evolution_records_nothing() {
    for table in ["attribute_history", "scope_history"] {
        let sql = writing(table);
        assert!(sql.contains(r#""entities" AS "te""#), "{sql}");
        assert!(sql.contains(r#""te"."id" = "i"."entity_id""#), "{sql}");
    }
}

/// The statement of `steps` releasing the claims of the replaced instances.
fn releasing(steps: Vec<(StepRole, String)>) -> String {
    steps
        .into_iter()
        .map(|(_, sql)| sql)
        .find(|sql| sql.contains(r#"DELETE FROM "attribute_history_instance_claims""#))
        .expect("a claim release")
}

/// A sibling stream is probed by the key of the intent's own Entity, so no
/// plan can read every stream of an attribute for each entry.
#[test]
fn every_sibling_stream_probe_is_keyed_by_the_entity_of_the_intent() {
    let key = r#"(SELECT "ie"."entity_key" FROM "entities" AS "ie" WHERE "ie"."id" = "i"."entity_id")"#;
    let sql = in_role(StepRole::Replace);
    assert!(sql.contains(&format!(r#""s2"."entity_key" = {key}"#)), "{sql}");
    assert!(!sql.contains(r#""s2"."entity_key" = "te"."entity_key""#), "{sql}");
}

/// The release gathers the claims it deletes from the entries first and joins
/// nothing: a delete joined to the entries carries each intent with all its
/// entries beside every claim, which costs the square of their number.
#[test]
fn the_claims_of_the_replaced_instances_are_released_without_a_join_to_the_entries() {
    assert_named_snapshot!(
        "intent-application-the-claims-of-the-replaced-instances-are-released-without-a-join-to-the-entries",
        step_text(&drain(), None, StepStatement::ReleasedClaims)
    );
}

/// The stream an entry extends is looked up behind `OFFSET 0` by its whole
/// grain, so no plan can read every stream of the Entity and test it against
/// every entry. The recording reads each recorded entry once, as the history
/// row it becomes beside its Entity, its attribute, the geometry its stream's
/// extent grows by (its reach, else its geometry) and the latest instant it
/// holds on any clause 4.11 axis.
#[test]
fn every_entry_looks_up_its_stream_on_its_own_by_its_whole_grain() {
    assert_named_snapshot!(
        "intent-application-every-entry-looks-up-its-stream-on-its-own-by-its-whole-grain",
        cte_text(&recording(), "recorded")
    );
}

/// Clause 4.5.1 makes at least one type part of an Entity: an intent that
/// observes an Entity with no evolution and states none is refused by name.
#[test]
fn an_observation_without_evolution_or_types_is_named_by_the_pre_check() {
    let (role, sql) = rendered_steps()
        .into_iter()
        .find(|(role, _)| *role == StepRole::RefuseUntyped)
        .expect("a pre-check");
    assert_eq!(role, StepRole::RefuseUntyped);
    assert!(sql.starts_with(r#"SELECT "i"."intent_key", "i"."entity_id""#), "{sql}");
    assert!(sql.contains(r#"(NOT cardinality("i"."entity_type_name_keys") > 0)"#), "{sql}");
    assert!(
        sql.contains(r#""e"."entry_kind" <> (2)"#),
        "an intent holding an entry that ends no instance observes: {sql}"
    );
    assert!(
        sql.contains(r#"(NOT ("e"."entry_kind" = (3) AND "e"."value_kind" = (0)))"#),
        "an intent holding the end of the Scope alone observes nothing: {sql}"
    );
    assert!(
        sql.contains(r#"(NOT EXISTS(SELECT 1 FROM "entities" AS "te" WHERE "te"."id" = "i"."entity_id" AND "te"."evolution_created_at" IS NOT NULL))"#),
        "{sql}"
    );
    let pre_check = position("SELECT");
    assert!(pre_check > position(r#"WITH "evolved""#), "the source's own evolutions count");
    assert!(pre_check < position(RECORDING), "an untyped intent's streams follow its refusal");
}

/// An evolution the application creates is invisible to every other writer
/// until the commit, so its streams are new and need no arbitration; the
/// streams of one that existed arbitrate on the grain. The recording reads the
/// evolutions from their identity rows, which the statements before it wrote.
#[test]
fn the_streams_of_an_evolution_the_statement_creates_are_inserted_without_arbitration() {
    let recording = recording();
    assert_named_snapshot!(
        "intent-application-the-streams-of-an-evolution-the-statement-creates-are-inserted-without-arbitration",
        format!(
            "{}\n{}\n{}",
            cte_text(&recording, "evolved"),
            cte_text(&recording, "created_streams"),
            cte_text(&recording, "existing_streams")
        )
    );
}

/// A stream the recording inserts counts under every type its evolution holds
/// once the evolutions are written: the types an existing evolution gained
/// were counted over the streams it held before, so the recording reads both
/// lists from the identity row, and never a stream relation.
#[test]
fn the_streams_the_recording_inserts_count_under_the_types_their_evolution_holds() {
    let recording = recording();
    let evolved = common_table(&recording, "evolved");
    assert!(
        evolved.contains(concat!(
            r#"AS (SELECT "te"."entity_key", "te"."evolution_type_name_keys", "te"."evolution_type_name_keys" FROM "entities" AS "te" "#,
            r#"WHERE "te"."entity_key" IN (SELECT "recorded"."entity_key" FROM "recorded")"#
        )),
        "{evolved}"
    );
    let census = common_table(&recording, "stream_census");
    assert!(
        census.contains(concat!(
            r#"FROM "created_streams" JOIN "evolved" ON "evolved"."entity_key" = "created_streams"."entity_key" "#,
            r#"INNER JOIN LATERAL (SELECT UNNEST("evolved"."new_types")"#
        )),
        "{census}"
    );
    assert!(
        census.contains(concat!(
            r#"FROM "existing_streams" JOIN "evolved" ON "evolved"."entity_key" = "existing_streams"."entity_key" "#,
            r#"INNER JOIN LATERAL (SELECT UNNEST("evolved"."old_types")"#
        )),
        "{census}"
    );
    assert!(!census.contains(r#""temporal_attribute_streams""#), "{census}");
}

/// The statements after the evolution upsert judge the ends of an instance
/// by the evolutions it created, and the stream census counts the streams of
/// the types an existing one gained, so it returns those evolutions alone.
#[test]
fn the_evolution_statement_returns_the_evolutions_it_created_or_gave_a_type() {
    let evolving = evolving();
    assert!(
        evolving.ends_with(&format!(
            r#"{EVOLVED_ROWS}{GAINED_TYPES} FROM "evolved" WHERE "evolved"."created" OR cardinality({GAINED_TYPES}) > 0"#
        )),
        "{evolving}"
    );
    assert_eq!(
        rendered_steps().iter().filter(|(role, _)| *role == StepRole::Evolve).count(),
        1,
        "one statement creates evolutions"
    );
}

/// The judgement shared by every statement reading the attribute entries of
/// an evolution, its created keys bound after the drain's claimed keys.
const JUDGED: &str = concat!(
    r#"(NOT ("e"."entry_kind" = 2 AND "te"."entity_key" = ANY(ARRAY [7,9]) AND "#,
    r#"("i"."first_typed_intent" IS NULL OR "i"."first_typed_intent" > "i"."intent_key")))"#
);

/// Applied on its own, the end of an instance finds the evolution its Entity
/// held before the batch or one an intent stating types at or before its own
/// created (clauses 4.5.6 and 5.6.16), so the batch drops the end of an
/// instance of an evolution it created before the first intent of its Entity
/// stating types, as a temporal read of the queue does: it is neither
/// recorded, nor replaces or claims an instance, nor extends a stream.
#[test]
fn every_statement_reading_attribute_entries_judges_the_ends_of_an_instance_by_the_evolutions_created() {
    for sql in [
        writing("attribute_history"),
        writing("attribute_history_instance_claims"),
        in_role(StepRole::Replace),
    ] {
        assert!(sql.contains(JUDGED), "{sql}");
    }
    let released = releasing(rendered_steps());
    assert!(released.contains(JUDGED), "{released}");
}

/// The part of `sql` reading attribute entries: all of it but the Scope rows
/// a recording statement inserts beside them.
fn attribute_part(sql: &str) -> &str {
    sql.split_once(r#", "recorded_scope" AS ("#).map_or(sql, |(attributes, _)| attributes)
}

/// A search of the source for each entry costs the square of the source's
/// size on any plan, so every statement reading attribute entries reads its
/// source once for them, in the drain and in a commit alike.
#[test]
fn every_statement_reading_attribute_entries_reads_its_source_once() {
    for (sql, source) in [
        (writing("attribute_history"), "\"temporal_append_intents\""),
        (writing("attribute_history_instance_claims"), "\"temporal_append_intents\""),
        (in_role(StepRole::Replace), "\"temporal_append_intents\""),
        (releasing(rendered_steps()), "\"temporal_append_intents\""),
        (writing_in(commit_steps(), "attribute_history"), "::temporal_intent[]"),
        (writing_in(commit_steps(), "attribute_history_instance_claims"), "::temporal_intent[]"),
        (releasing(commit_steps()), "::temporal_intent[]"),
    ] {
        assert_eq!(attribute_part(&sql).matches(source).count(), 1, "{sql}");
    }
}

/// A stream of an evolution the statement created is not given to an end of
/// an instance coming before every intent of its Entity stating types, while
/// one of an evolution that existed is, as the read shows it: the fused
/// statement judges each by the evolution's own row.
#[test]
fn the_grains_of_a_created_evolution_leave_out_the_ends_of_an_instance_before_its_first_typed_intent() {
    let fused = fused_text(false);
    let grains = common_table(&fused, "recorded");
    assert!(
        grains.contains(concat!(
            r#"AND (NOT ("e"."entry_kind" = 2 AND "evolved"."created" AND "#,
            r#"("i"."first_typed_intent" IS NULL OR "i"."first_typed_intent" > "i"."intent_key")))"#
        )),
        "{grains}"
    );
}

/// Clause 4.18 ends a Scope that has been set, so a batch drops the end of the
/// Scope of an evolution it created before the first intent of its Entity
/// stating types, as it drops the end of an instance and as the read judges it.
/// Every other Scope entry needs an evolution but no order among the intents.
#[test]
fn the_end_of_a_scope_is_judged_by_the_evolutions_created() {
    let scopes = scope_insert();
    assert!(
        scopes.contains(concat!(
            r#"(NOT ("e"."entry_kind" = (3) AND "e"."value_kind" = (0) AND "te"."entity_key" = ANY(ARRAY [7,9]) AND "#,
            r#"("i"."first_typed_intent" IS NULL OR "i"."first_typed_intent" > "i"."intent_key")))"#
        )),
        "{scopes}"
    );
}

/// Only the statements that decide an ending by the evolutions the application
/// created name their keys, in the drain and in a commit alike.
#[test]
fn only_the_statements_after_the_evolutions_name_the_created_keys() {
    let record = WriteRecord::restored(WriteId::mint(), recorded_at());
    let sources = [
        IntentSource::Queued {
            keys: &[3, 5],
            reach: TemporalIntentReach::ALL.to_vec(),
        },
        IntentSource::Bound {
            record: &record,
            intents: &[],
            established: &[],
        },
    ];
    for source in &sources {
        let naming: Vec<(StepRole, bool)> = steps_over(source, None)
            .into_iter()
            .map(|(role, sql)| (role, sql.contains(CREATED_ARRAY)))
            .collect();
        assert_eq!(
            naming,
            [
                (StepRole::Evolve, false),
                (StepRole::RefuseUntyped, false),
                (StepRole::Replace, true),
                (StepRole::Write, true),
                (StepRole::Claim, true),
                (StepRole::Write, true),
                (StepRole::Write, true),
            ]
        );
    }
}

/// Each recorded entry looks its grain's stream up in the recording's
/// snapshot, and only the grains holding none are aggregated, one row a
/// grain, so a write extending streams that exist seeds no value and inserts
/// no stream.
#[test]
fn the_grains_the_recording_lacks_a_stream_of_are_aggregated_one_row_a_grain() {
    assert_named_snapshot!(
        "intent-application-the-grains-the-recording-lacks-a-stream-of-are-aggregated-one-row-a-grain",
        cte_text(&recording(), "grains")
    );
}

/// A stream is inserted with the combinations and the box of the instances
/// its entries record, so the mask and extent growth beside the history,
/// which cannot see it, finds nothing to add and the row is written once
/// (clause 5.7.4.4).
#[test]
fn a_stream_is_inserted_with_the_shapes_and_extent_of_its_entries() {
    let recording = recording();
    let grains = common_table(&recording, "grains");
    assert!(
        grains.contains(r#"COALESCE(bit_or((B'1'::bit(80) >> ((("ah"."attribute_kind" - 1) * (10))"#),
        "{grains}"
    );
    assert!(grains.contains(r#"ST_Envelope(ST_Collect(ST_Force2D("ah"."extent_geometry")))"#), "{grains}");
    assert!(
        recording.contains(r#"SELECT "grains"."entity_key", "grains"."attribute_name_key", "grains"."dataset_key", "grains"."shape_mask", "grains"."value_extent" FROM "grains""#),
        "{recording}"
    );
}

/// The streams are keyed in the order the history insert reaches their
/// entries (each grain's first intent, then its lowest write ordinal, as the
/// grains carry them), so the history rows arrive in ascending stream key
/// and every index led by it is extended at its right edge.
#[test]
fn the_streams_of_a_typed_entity_are_keyed_in_the_order_its_entries_are_recorded() {
    let recording = recording();
    assert_eq!(
        recording
            .matches(r#"ORDER BY "grains"."first_intent" ASC, "grains"."first_ordinal" ASC"#)
            .count(),
        2,
        "{recording}"
    );
}

/// The intents that state no type extend only an evolution that exists, so
/// only an attribute entry of theirs keeps a commit off the fused statement,
/// which reads the evolutions its entity writes established alone. The
/// recording reads every intent of an Entity holding an evolution, stating
/// types or not, so it inserts their streams too.
#[test]
fn only_an_intent_stating_no_type_holds_an_untyped_attribute_entry() {
    let recorded = common_table(&recording(), "recorded").to_owned();
    assert!(!recorded.contains(r#"cardinality("i"."entity_type_name_keys")"#), "{recorded}");
    assert!(recorded.contains(r#""te"."evolution_created_at" IS NOT NULL"#), "{recorded}");
    let untyped = |entries: Vec<TemporalAppendEntry>| {
        let mut untyped = intent(entries);
        untyped.entity_types.clear();
        record_of(&untyped)
    };
    let reaches = |intents: &[TemporalIntentRecord]| needs_met(intents)[5];
    assert!(reaches(&[untyped(vec![tombstone()])]));
    assert!(!reaches(&[untyped(Vec::new())]));
    assert!(!reaches(&[untyped(vec![TemporalAppendEntry::Scope {
        observation: ScopeObservation::Deleted,
        kind: ScopeEntryKind::Event,
        observed_at: None,
        times: EntryTimes::at(DateTime::UNIX_EPOCH),
    }])]));
    let typed = intent(vec![
        tombstone(),
        observation(
            TemporalValue::Number {
                number: JsonNumber::from(1),
                datatype: None,
            },
            InstanceIdentity::generate(),
            None,
        ),
    ]);
    assert!(!reaches(&[record_of(&typed)]));
}

/// Clause 4.5.7: a supplied `instanceId` names one instance across every
/// `datasetId` of the attribute, so the row it replaces is sought on every
/// sibling stream, by that identifier and never by its instant: by the UUID of
/// one in the form the broker mints, else by its text. The row is read rather
/// than deleted in place, so the delete that follows can bind its stream, write
/// clock and `instanceId`.
#[test]
fn a_replaced_instance_is_sought_across_every_dataset_of_its_attribute_in_the_column_that_holds_it() {
    assert_named_snapshot!(
        "intent-application-a-replaced-instance-is-sought-across-every-dataset-of-its-attribute-in-the-column-that-holds-it",
        step_text(&drain(), None, StepStatement::ReplacedInstances)
    );
}

/// The statements an application of one supplied `instanceId` runs in the
/// branch of `target`.
fn supplied_steps(target: &ContextTarget) -> Vec<StepStatement> {
    let intents = [record_of(&intent(vec![observation_minted_elsewhere()]))];
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &[],
    };
    ApplicationPlan::of(&source)
        .steps()
        .into_iter()
        .filter(|step| step.runs_for(&source, target))
        .map(|step| step.statement)
        .collect()
}

/// An application in a Snapshot branch records one commit, whose one intent
/// for an Entity names an instance once, so the replacement alone keeps the
/// instance single there. In the live branch a drain applies several intents of
/// an Entity at once, which the claims tell apart.
#[test]
fn a_snapshot_branch_replaces_a_named_instance_and_claims_none() {
    let snapshot = ContextTarget::Snapshot(SnapshotTarget::published(
        SnapshotKey::try_from(3).expect("a positive key"),
        "urn:ngsi-ld:Snapshot:3".parse().expect("a valid identifier"),
    ));
    assert_eq!(
        supplied_steps(&snapshot),
        [
            StepStatement::EvolutionsAndMemberships,
            StepStatement::ReplacedInstances,
            StepStatement::Recording
        ]
    );
    assert_eq!(
        supplied_steps(&ContextTarget::Live),
        [
            StepStatement::EvolutionsAndMemberships,
            StepStatement::ReplacedInstances,
            StepStatement::ReleasedClaims,
            StepStatement::Claims,
            StepStatement::Recording
        ]
    );
}

/// Clause 4.5.6 gives the temporal Scope no `instanceId`, so a Scope row is
/// named by its write identity alone: no step reads Scope rows to replace
/// them, and an entry recorded once is absorbed by the insert's conflict
/// target.
#[test]
fn a_scope_row_is_recorded_under_its_write_identity_alone() {
    let scopes = writing("scope_history");
    assert!(
        scopes.contains(r#"ON CONFLICT ("recorded_at", "write_id", "write_ordinal") DO NOTHING"#),
        "{scopes}"
    );
    assert!(!scopes.contains("instance_id"), "{scopes}");
    assert!(
        rendered_steps()
            .iter()
            .filter(|(role, _)| *role == StepRole::Replace)
            .all(|(_, sql)| !sql.contains("scope_history"))
    );
}

/// The claims' primary key is what refuses two instances naming one
/// `instanceId`, so the claim insert has no conflict action to absorb one.
#[test]
fn a_duplicate_claim_fails_the_claim_insert() {
    let claims = writing("attribute_history_instance_claims");
    assert!(claims.contains(r#"("entity_key", "attribute_name_key", "verbatim_instance_id")"#), "{claims}");
    assert!(!claims.contains("ON CONFLICT"), "{claims}");
}

/// Clause 4.5.2.2 has an `instanceId` identify one instance uniquely. A read
/// answers a queued instance the broker named, so a client can write under its
/// identifier before the drain applied it, and one batch then holds both. The
/// entry of the first stakes the identifier the second supplied, so the claims
/// refuse the batch and its intents are applied one after the other, where the
/// second finds the row of the first and replaces it. The entries are compared
/// in one pass over the source.
#[test]
fn an_instance_the_broker_named_is_claimed_where_another_entry_supplies_its_identifier() {
    assert_named_snapshot!(
        "intent-application-an-instance-the-broker-named-is-claimed-where-another-entry-supplies-its-identifier",
        step_text(&drain(), None, StepStatement::Claims)
    );
}

/// The recorded entries are read once, into one materialized relation of the
/// history rows they become, and every write of the recording reads that
/// relation: the history insert, the horizon raise, the growth of the stream
/// extents and shape masks, and the bucket growth.
#[test]
fn an_application_records_its_attribute_entries_in_one_statement() {
    assert!(position(r#"INSERT INTO "attribute_history_instance_claims""#) < position(RECORDING));
    assert_named_snapshot!(
        "intent-application-an-application-records-its-attribute-entries-in-one-statement",
        step_text(&drain(), None, StepStatement::Recording)
    );
}

/// Clause 5.7.4.4 decides eligibility from every family and shape a stream
/// holds, and a temporal query on an axis no bucket keys reads its candidates
/// through the stream extents, so the application grows each stream's mask
/// by the combination of each recorded instance carrying a value, as the
/// aggregation projection refines it, and its extent by the 2D box of the
/// reach, else the geometry, each history row stores. A tombstone carries no
/// value and adds no combination; a tombstone, a value of another kind and an
/// empty geometry (IETF RFC 7946 section 3.1) have no box and grow no extent.
/// IETF RFC 7946 section 3.1.1 makes altitude optional per position, so one
/// application can record a geometry with altitude beside one without on one
/// stream, which `ST_Collect` gathers only flattened. A stream is rewritten
/// only where its extent misses the box or its mask lacks a combination, and
/// each column keeps its value where only the other grows, in one update,
/// since PostgreSQL changes a row once per statement.
#[test]
fn an_application_grows_each_stream_extent_and_mask_in_one_update_only_where_either_grows() {
    assert_named_snapshot!(
        "intent-application-an-application-grows-each-stream-extent-and-mask-in-one-update-only-where-either-grows",
        cte_text(&recording(), "grown_streams")
    );
}

/// A Snapshot branch records its history, grows its streams and its buckets
/// and raises its horizons in its own relations, and looks its streams up
/// there.
#[test]
fn a_snapshot_application_records_in_its_own_relations() {
    let schema = Alias::new("snap_4").into_iden();
    assert_named_snapshot!(
        "intent-application-a-snapshot-application-records-in-its-own-relations",
        step_text(&drain(), Some(&schema), StepStatement::Recording)
    );
}

/// Every path that applies entries applies them exactly once, so the history
/// insert carries no conflict target, and reads each row's columns, the
/// repaired geometry among them, from the recorded relation.
#[test]
fn attribute_history_is_inserted_without_a_conflict_target() {
    let history = recording();
    let insert = &history[history.find(r#") INSERT INTO "attribute_history""#).expect("the history insert") + 2..];
    assert_named_snapshot!("intent-application-attribute-history-is-inserted-without-a-conflict-target", laid_out(insert));
}

/// A Scope row is named by its write identity, its label path cast to the
/// `ltree` a `scopeQ` matches.
#[test]
fn scope_history_is_inserted_under_its_write_identity() {
    assert_named_snapshot!(
        "intent-application-scope-history-is-inserted-under-its-write-identity",
        laid_out(&writing("scope_history"))
    );
}

/// Clause 5.7.4.4 step S3 reads a temporal geo-query's candidates through the
/// buckets, so the application grows them in the statement recording the
/// history rows they summarise, one row per stream and bucket of
/// `observedAt`, collected flattened. A tombstone records no value, a value
/// of another kind no geometry and an empty geometry (IETF RFC 7946 section
/// 3.1) no coordinates, so none has a box to grow a bucket by, and clause 4.11
/// places an instance without `observedAt` in no window on it.
#[test]
fn an_application_upserts_the_bucket_of_each_stream_and_observed_bucket() {
    assert_named_snapshot!(
        "intent-application-an-application-upserts-the-bucket-of-each-stream-and-observed-bucket",
        cte_text(&recording(), "grown_buckets")
    );
}

/// A commit whose entity writes established every evolution its intents state
/// types for, recording attribute entries of those intents alone, is planned
/// as one statement writing the evolutions, the missing streams and the
/// history. A source holding an untyped observation beside attribute entries
/// and no client-supplied `instanceId` has its recording refuse the
/// observation; any other source runs the steps one after the other.
#[test]
fn the_fused_statement_records_exactly_a_source_whose_every_typed_entity_its_commit_established() {
    let established = established();
    let observing = |index: u8, instance: InstanceIdentity| {
        let mut typed = intent(vec![observation(
            TemporalValue::Number {
                number: JsonNumber::from(42),
                datatype: None,
            },
            instance,
            None,
        )]);
        typed.entity_id = vehicle(index);
        record_of(&typed)
    };
    let plan = |intents: &[TemporalIntentRecord], established: &[EstablishedEvolution]| {
        ApplicationPlan::of(&IntentSource::Bound {
            record: &COMMIT_RECORD,
            intents,
            established,
        })
    };
    let both = [observing(1, InstanceIdentity::generate()), observing(3, InstanceIdentity::generate())];
    assert_eq!(plan(&both, &established), ApplicationPlan::Fused);
    assert_eq!(plan(&both, &[]), ApplicationPlan::Sequenced, "every evolution is proposed");
    let unestablished = [observing(1, InstanceIdentity::generate()), observing(2, InstanceIdentity::generate())];
    assert_eq!(plan(&unestablished, &established), ApplicationPlan::Sequenced, "one evolution is proposed");
    let claimed = [observing(1, InstanceIdentity::Verbatim("urn:x".parse().expect("an instance identifier")))];
    assert_eq!(plan(&claimed, &established), ApplicationPlan::Sequenced, "a client instanceId");
    let mut untyped = intent(vec![tombstone()]);
    untyped.entity_types.clear();
    untyped.entity_id = vehicle(3);
    let with_untyped = [observing(1, InstanceIdentity::generate()), record_of(&untyped)];
    assert_eq!(plan(&with_untyped, &established), ApplicationPlan::Sequenced, "an untyped attribute entry");
    let mut unobserved = intent(Vec::new());
    unobserved.entity_types.clear();
    unobserved.entity_id = vehicle(3);
    let with_unobserved = [observing(1, InstanceIdentity::generate()), record_of(&unobserved)];
    assert_eq!(
        plan(&with_unobserved, &established),
        ApplicationPlan::RefusingRecording,
        "an untyped observation beside attribute entries"
    );
    let claimed_unobserved = [
        observing(1, InstanceIdentity::Verbatim("urn:x".parse().expect("an instance identifier"))),
        record_of(&unobserved),
    ];
    assert_eq!(
        plan(&claimed_unobserved, &established),
        ApplicationPlan::Sequenced,
        "an untyped observation beside a client instanceId"
    );
    assert_eq!(plan(&[vehicle_intent(1)], &established), ApplicationPlan::Sequenced, "no attribute entry");
    assert_eq!(ApplicationPlan::of(&drain()), ApplicationPlan::Sequenced);
    let roles = |plan: ApplicationPlan| plan.steps().iter().map(|step| step.role).collect::<Vec<_>>();
    assert_eq!(roles(ApplicationPlan::Fused), [StepRole::Evolve]);
    assert_eq!(roles(ApplicationPlan::RefusingRecording), [StepRole::Evolve, StepRole::RefuseUntyped]);
    assert_eq!(
        roles(ApplicationPlan::Sequenced),
        [
            StepRole::Evolve,
            StepRole::RefuseUntyped,
            StepRole::Replace,
            StepRole::Write,
            StepRole::Claim,
            StepRole::Write,
            StepRole::Write,
        ]
    );
}

/// The fused statement of a commit recording the intents of the Vehicles 1
/// and 3, whose entity writes established both evolutions, as the driver
/// receives it, laid out when `layout` says so.
fn fused_text(layout: bool) -> String {
    let intents = [vehicle_intent(1), vehicle_intent(3)];
    let established = established();
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &established,
    };
    if layout {
        return step_text(&source, None, StepStatement::Fused);
    }
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(&source, EntryReads::Everything, &CREATED, QueueCheck::Unchecked, &mut arguments);
    text_of(StepStatement::Fused.built(&staged, None).expect("the statement builds"), arguments)
}

/// The fused statement writes the evolutions and the streams their entries
/// lack as the evolution statement does, reads the recorded rows from the
/// evolutions it reads, keys each by the stream the snapshot holds, else the
/// one it inserts, records them as the recording statement does, and returns
/// what the evolution statement returns.
#[test]
fn a_commit_establishing_every_evolution_records_its_attribute_entries_in_one_statement() {
    assert_named_snapshot!(
        "intent-application-a-commit-establishing-every-evolution-records-its-attribute-entries-in-one-statement",
        fused_text(true)
    );
}

/// The intent of a deletion of the Vehicle 3: the end of an instance, beside
/// an observation stating no type.
fn deletion_intents() -> [TemporalIntentRecord; 2] {
    let mut ended = intent(vec![tombstone()]);
    ended.entity_types.clear();
    ended.entity_id = vehicle(3);
    let mut unobserved = intent(Vec::new());
    unobserved.entity_types.clear();
    unobserved.entity_id = vehicle(3);
    [record_of(&ended), record_of(&unobserved)]
}

/// Clauses 4.5.7, 4.5.8 and 4.8 read an Entity's history in commit order. A
/// live commit's fused statement reads its intents and the evolutions its
/// entity writes established as no row at all while an intent of its Entities
/// is queued, so it writes nothing then, and it answers whether one is before
/// each evolution it changed, else on a row of its own.
#[test]
fn a_guarded_fused_statement_records_nothing_while_an_intent_of_its_entities_is_queued() {
    let intents = [vehicle_intent(1), vehicle_intent(3)];
    let established = established();
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &established,
    };
    assert_named_snapshot!(
        "intent-application-a-guarded-fused-statement-records-nothing-while-an-intent-of-its-entities-is-queued",
        guarded_step_text(&source, StepStatement::Fused)
    );
}

/// A guarded recording answers only whether an intent of its Entities is
/// queued, its history insert running beside the other writes.
#[test]
fn a_guarded_recording_answers_whether_an_intent_of_its_entities_is_queued() {
    let intents = deletion_intents();
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &[],
    };
    assert_named_snapshot!(
        "intent-application-a-guarded-recording-answers-whether-an-intent-of-its-entities-is-queued",
        guarded_step_text(&source, StepStatement::Recording)
    );
}

/// Clause 4.5.1 makes at least one type part of an Entity, so an observation
/// stating none refuses the application when its Entity holds no evolution.
/// With no instance claim between the refusal and the recording, the
/// recording answers the observations it refuses, ordered by intent, and a
/// guarded one answers first whether an intent of its Entities is queued.
#[test]
fn the_recording_answers_the_untyped_observations_it_refuses() {
    let intents = deletion_intents();
    let source = IntentSource::Bound {
        record: &COMMIT_RECORD,
        intents: &intents,
        established: &[],
    };
    assert_eq!(ApplicationPlan::of(&source), ApplicationPlan::RefusingRecording);
    assert_named_snapshot!(
        "intent-application-the-recording-answers-the-untyped-observations-it-refuses",
        step_text(&source, None, StepStatement::RefusingRecording)
    );
    assert_named_snapshot!(
        "intent-application-a-guarded-recording-answers-the-guard-before-the-untyped-observations-it-refuses",
        guarded_step_text(&source, StepStatement::RefusingRecording)
    );
}

/// Only the statements a live write's history starts with read the queue:
/// the fused statement and the recordings. Every other step runs after one of
/// them, or is read behind a queue read of its own.
#[test]
fn only_the_statements_a_live_history_starts_with_read_the_queue() {
    let guardable = [StepStatement::Fused, StepStatement::Recording, StepStatement::RefusingRecording];
    for statement in [
        StepStatement::Fused,
        StepStatement::EvolutionsAndMemberships,
        StepStatement::UntypedObservations,
        StepStatement::ReplacedInstances,
        StepStatement::ReleasedClaims,
        StepStatement::Claims,
        StepStatement::Recording,
        StepStatement::RefusingRecording,
        StepStatement::ScopeHistory,
        StepStatement::History,
    ] {
        let expected = if guardable.contains(&statement) {
            QueueReading::Guardable
        } else {
            QueueReading::Unguardable
        };
        assert_eq!(statement.queue_reading(), expected, "{statement:?}");
    }
}

/// The drain reads the queue itself, so a guard asked of its source is none.
#[test]
fn a_queued_source_is_never_guarded() {
    let source = drain();
    let mut arguments = StatementArguments::default();
    let staged = StagedSource::new(&source, EntryReads::Everything, &CREATED, QueueCheck::Guarded, &mut arguments);
    assert_eq!(staged.guard(), None);
}
