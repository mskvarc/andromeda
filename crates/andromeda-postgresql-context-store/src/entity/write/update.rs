//! The batch update: one statement that writes each staged entity's edited
//! attribute instances and rewrites its search and lifecycle rows.

use crate::{
    current_attribute::{
        staged_grains::{GrainArrays, GrainSlots, StagedGrains, grains_cte, with_grains_alias},
        staged_removals::with_removals_alias,
        staged_rows::{InstanceSlots, StagedRows},
        staging::{instances_cte, with_instances_alias},
        write::{DroppedRows, added_rows, dropped_rows, moved_rows, rewritten_rows, vanished_rows, with_dropped_using},
    },
    entity::{
        census::{
            counted_members::CountedMembers,
            delta::{CensusChange, CensusStatements},
        },
        params::PreparedEntityColumns,
        repo::EntityRepository,
        staged_geometry::{kept_column, staged_column},
        types_present::types_present,
        write::{
            latest_instant::LatestInstant,
            location_row::{first_location, relocated},
            search_image::SearchImage,
            search_rewrite::search_rewrite,
            staging::{ProjectedWrite, entity_slots, projection_cte, slot_exprs, update_staging_columns, with_staged_alias},
            statement_ctes::{Added, Attrs, Dropped, Ents, Gone, Located, Moved, Relocated, Srch, Stamped},
            type_membership::{Mbrs, Strays, Unflagged, added_memberships, dropped_memberships},
            update_anchor::{UpdatedRow, anchor_columns, answered_columns, update_anchor, written_states},
            version_guard::expectation_slots,
            write_failure::entity_write_failure,
        },
        written_states::WrittenStates,
    },
    error::ContextStoreError,
    store_invariant::{GuardedEntityWrite, StoreInvariant},
};
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_postgresql_schema::current::{Entities, EntitySearch};
use andromeda_postgresql_seaquery::{
    cast::cast,
    clock::now,
    delete_using::DeleteUsing,
    pg_type::PostgresType,
    statement_arguments::StatementArguments,
    statement_shapes::{ShapedStatement, StatementShapes},
    statement_slot::Slot,
    unnest::UnnestAliased,
};
use andromeda_telemetry::statement::{ObservedStatement, observe_statement};
use chrono::{DateTime, Utc};
use sea_query::{CommonTableExpression, Expr, ExprTrait, IntoIden, Query, WithClause, WithQuery};
use sqlx::{Postgres, Transaction};

/// Build the batch update of `entities`, each held to its entry of
/// `expected` and modified at `accepted_at`, with the attribute
/// instance rows `rows` and the grains `grains` stage for them, setting the
/// Temporal Evolution of those staged as establishing it.
///
/// ```sql
/// WITH proj AS (SELECT … FROM UNNEST($1::text[], …, $14::bigint[]) AS d(…)),
///      stamped AS (UPDATE entities SET write_count = CASE WHEN <refused> THEN entities.write_count ELSE entities.write_count + 1 END,
///                                      modified_at = CASE WHEN <refused> THEN entities.modified_at ELSE $accepted_at END,
///                                      expires_at = CASE WHEN <refused> THEN entities.expires_at ELSE proj.expires_at END, …,
///                                      evolution_modified_at = CASE WHEN proj.establishes_evolution AND NOT <refused>
///                                                                   THEN GREATEST(entities.evolution_modified_at, $accepted_at)
///                                                                   ELSE entities.evolution_modified_at END, …
///               FROM proj
///               WHERE entities.id = proj.id
///                 AND (proj.expected_entity_key IS NULL
///                      OR (entities.entity_key = proj.expected_entity_key AND entities.write_count = proj.expected_write_count))
///               RETURNING entities.entity_key, entities.id,
///                         CASE WHEN new.write_count = old.write_count THEN <latest of old> END AS latest_instant,
///                         proj.establishes_evolution, old.evolution_modified_at, old.evolution_type_name_keys),
///      ents AS (SELECT entity_key, id FROM stamped WHERE latest_instant IS NULL),
///      srch(entity_key, id, old_types, new_types, old_instance_names, …) AS
///              (UPDATE entity_search SET entity_type_name_keys = proj.entity_type_name_keys, … FROM ents, proj
///               WHERE proj.id = ents.id AND entity_search.entity_key = ents.entity_key
///                 AND (entity_search.entity_type_name_keys IS DISTINCT FROM proj.entity_type_name_keys OR … )
///               RETURNING entity_search.entity_key, ents.id, old.entity_type_name_keys, new.entity_type_name_keys, …),
///      strays AS (DELETE FROM entity_type_members WHERE (entity_type_name_key, id) IN
///                 (SELECT <old type the new row lacks>, srch.id FROM srch …)),
///      mbrs AS (INSERT INTO entity_type_members (…) SELECT srch.entity_key, <new type the old row lacked>, srch.id FROM srch …),
///      relocated AS (UPDATE entity_location SET …, location = CASE WHEN proj.loc_kept THEN entity_location.location ELSE proj.location END, …,
///                           written_xid = pg_current_xact_id() FROM ents, proj
///                    WHERE proj.id = ents.id AND entity_location.entity_key = ents.entity_key AND (<a projected column differs>)),
///      located AS (INSERT INTO entity_location (…) SELECT ents.entity_key, proj.… FROM ents JOIN proj ON proj.id = ents.id
///                  WHERE proj.location IS NOT NULL AND NOT proj.loc_kept AND NOT EXISTS (<the Entity's location row>)),
///      instances AS (SELECT r.id, r.attribute_name_key, …, r.shift, r.after_attribute_name_key, r.after_dataset_key, r.rank
///                    FROM UNNEST($25::text[], …) AS r(…)),
///      grains AS (SELECT g.id, g.attribute_name_key, g.dataset_key, g.ordinal, g.shift FROM UNNEST($54::text[], …) AS g(…)),
///      gone AS (DELETE FROM current_attributes WHERE entity_key IN (SELECT entity_key FROM ents WHERE id = ANY($59::text[]))
///               AND (<the row's grain>) NOT IN (<every staged grain>)),
///      removed AS NOT MATERIALIZED (SELECT ents.entity_key, k.attribute_name_key, k.first_key, k.last_key
///                                   FROM ents JOIN UNNEST($60::text[], …) AS k(id, attribute_name_key, first_key, last_key) ON k.id = ents.id
///                                   OFFSET 0),
///      dropped AS (DELETE FROM current_attributes AS doomed USING removed
///                  WHERE doomed.entity_key = removed.entity_key AND doomed.attribute_name_key = removed.attribute_name_key
///                    AND doomed.dataset_key = ANY(($64::text[])[removed.first_key:removed.last_key])),
///      moved AS (UPDATE current_attributes SET ordinal = COALESCE(reordered.ordinal, current_attributes.ordinal + reordered.shift)
///                FROM (SELECT ents.entity_key, grains.attribute_name_key, grains.dataset_key, grains.ordinal, grains.shift
///                      FROM ents JOIN grains ON grains.id = ents.id OFFSET 0) AS reordered
///                WHERE <the row's grain> = <the moved grain> AND (current_attributes.ordinal) IS DISTINCT FROM (<its new ordinal>)),
///      attrs AS (UPDATE current_attributes SET ordinal = COALESCE(restated.ordinal, current_attributes.ordinal + restated.shift), …
///                FROM (SELECT ents.entity_key, instances.…, instances.shift FROM ents JOIN instances ON instances.id = ents.id OFFSET 0) AS restated
///                WHERE <the row's grain> = <the staged grain> AND (current_attributes.ordinal, …) IS DISTINCT FROM (<its new ordinal>, …)),
///      added AS (INSERT INTO current_attributes (entity_key, …)
///                SELECT ents.entity_key, …, COALESCE(instances.ordinal, <the stored ordinal of the kept row before it, or -1> + instances.rank), …
///                FROM ents JOIN instances ON instances.id = ents.id WHERE NOT EXISTS (<the stored row of the staged grain>)),
///      census_shapes AS (SELECT <image arrays>, SUM(±1) FROM srch … GROUP BY <image arrays>),
///      census_instances AS (SELECT <shape>, name_key, kind, COUNT(*) … FROM census_shapes … GROUP BY name_key, kind),
///      census_types AS (INSERT INTO entity_type_census …), census_type_attributes AS (…), census_attributes AS (…),
///      census_carriers AS (INSERT INTO entity_type_carrier_census …)
/// SELECT id, now(), latest_instant, establishes_evolution, held_modified_at, held_type_keys FROM stamped
/// ```
///
/// `<refused>` is `GREATEST(entities.modified_at, entities.evolution_modified_at,
/// proj.queued_at) > $accepted_at`: the Entity holds an instant later than the
/// write's.
///
/// Each written row comes back with `now()`, the transaction timestamp: the
/// store's own clock, which orders the change against a Subscription's
/// lifecycle the same way whichever broker committed either.
///
/// The identity row is the anchor ([`update_anchor`]): it counts the write,
/// stamps the clause 4.8 `modifiedAt` and replaces both expiries, which are
/// derived from the state just written: an entity whose new state no longer
/// carries `expiresAt` (clause 4.22) must not keep an expiry instant that would
/// later delete it. An entity staged as establishing is one whose commit may
/// record its history in the same transaction, in one intent stating the
/// Entity's types, and the anchor merges what that history makes of its
/// Temporal Evolution into the same version of the row, answering the
/// evolution the row held: the history application reads what it gained, and
/// the commit puts it back where the history lands elsewhere.
/// Its expectation columns are nullable so one statement carries both an
/// unconditional overwrite and a compare-and-set in the same batch: a null
/// expectation matches whatever is there, a non-null one matches only an
/// untouched row. An identifier that does not come back therefore means
/// either "gone" or "moved on", and which of those it is depends on the
/// precondition the caller attached. No column the anchor writes is in an
/// index unless it changed, so the update stays a heap-only tuple.
///
/// An Entity holding an instant later than `accepted_at` keeps every column
/// as it was, its write count included, and its row answers that instant: the
/// condition reads the row the anchor writes, after any writer it waited on.
/// It is not one of `ents`, so nothing else of the write lands.
///
/// Every other relation is written only for the entities whose anchor landed.
/// The attribute instances are written as each entity's edit says
/// ([`RowEdit`](crate::current_attribute::row_edit::RowEdit)): a staged row
/// updates its stored grain (clause 4.5.5) in place, keeping its `createdAt` in
/// the live context and taking the staged one in a Snapshot, or is inserted when the grain is new; a moved grain moves its row to the
/// ordinal it carries, and each (Entity, attribute) removal group deletes the
/// rows of its dataset keys; and an entity
/// whose staged rows are every row it keeps, named in the overwritten list,
/// loses every stored grain none of them has. A row the edit does not name is
/// not touched. The ordinals strictly increase along each Entity's written
/// order, gaps allowed: a row takes an absolute ordinal or its stored one
/// shifted past the new instances before it, and a new instance follows the
/// stored ordinal of the kept row before it. Each sub-statement reads the
/// statement's snapshot, so that stored ordinal is the one the row held before
/// the statement, and a deletion moves no row. `chk_ca_ordinal_ceiling` refuses
/// an ordinal of 2^30 or more ([`entity_write_failure`]). A stored grain is reached by a probe of its primary key and a
/// new one inserted plainly, so no row is locked before it is written
/// ([`rewritten_rows`], [`added_rows`]); a moved grain reaches its row by the
/// same probe ([`moved_rows`]), and a removal group its rows by one index scan
/// of its key set ([`dropped_rows`]). The search row is rewritten only where
/// a projected column actually differs from what is stored: `IS DISTINCT FROM`
/// on every column, so a value-only write and a move leave it and every search
/// index untouched. The location row ([`relocated`], [`first_location`]) is
/// written the same way, where the hoisted `location`, its reach, its expiry
/// or the types differ. A geometry the write leaves as the stored row holds it
/// is staged as kept, with no EWKB: the statement neither parses nor validates
/// nor compares its positions, and a row rewritten for another column keeps
/// the stored geometry. The type memberships and the discovery census move
/// with the search row: both are
/// derived from the pre- and post-image its write returns (PostgreSQL 18
/// `RETURNING old.*, new.*`), which is the row the write actually replaced,
/// found after any concurrent writer it waited on. A value-only write rewrites
/// no search row, so it moves no membership and counts nothing. A batch whose
/// every Entity keeps the types and attribute instances the census counts
/// ([`CountedMembers::AsStored`]) carries no census part at all, so no ledger
/// is planned, locked or written.
///
/// # Errors
///
/// Returns [`ContextStoreError::StatementBuild`] if the membership or row
/// insert ever stops matching its column list, which their fixed shapes make
/// unreachable.
pub(super) fn entity_update_statement<'run>(
    target: &ContextTarget,
    entities: &'run PreparedEntityColumns,
    rows: StagedRows<'run>,
    grains: StagedGrains<'run>,
    expected: &[Option<EntityVersion>],
    accepted_at: DateTime<Utc>,
) -> Result<ShapedStatement<'run>, ContextStoreError> {
    let mut arguments = StatementArguments::default();
    let mut staged_entities = entity_slots(&mut arguments, entities, &staged_column(&entities.locations));
    staged_entities.push(arguments.value(kept_column(&entities.locations)));
    staged_entities.extend(expectation_slots(&mut arguments, expected));
    staged_entities.push(arguments.value(entities.establishes_evolution.as_slice()));
    let shape = UpdateShape {
        target: target.clone(),
        entities: staged_entities,
        instances: rows.into_slots(&mut arguments),
        grains: grains.into_slots(&mut arguments),
        accepted_at: arguments.value(accepted_at),
        counted: entities.counted_members,
    };
    UPDATES.try_shaped(&shape, arguments, update_tree)
}

/// The shape of the update: its branch, and the slots its values are
/// supplied in.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct UpdateShape {
    /// The branch written.
    target: ContextTarget,
    /// The sixteen entity staging columns, in [`update_staging_columns`]
    /// order.
    entities: Vec<Slot>,
    /// The attribute instance rows.
    instances: InstanceSlots,
    /// The grains moved and removed, and the Entities overwritten.
    grains: GrainSlots,
    /// The instant the write was accepted at.
    accepted_at: Slot,
    /// Whether the batch may change a member the census counts, which decides
    /// whether the statement carries the census part.
    counted: CountedMembers,
}

/// The text of the update, one per branch.
static UPDATES: StatementShapes<UpdateShape> = StatementShapes::new();

/// The update of `shape` ([`entity_update_statement`]).
fn update_tree(shape: &UpdateShape) -> Result<DeleteUsing<UnnestAliased<WithQuery>>, ContextStoreError> {
    let UpdateShape {
        target,
        entities,
        instances,
        grains,
        accepted_at,
        counted,
    } = shape;
    let columns = update_staging_columns();
    let GrainArrays {
        moved,
        removed: removals,
        overwritten,
    } = grains.arrays();

    let dropped = dropped_memberships(target);
    let DroppedRows { removed, deletion } = dropped_rows(target, Ents, removals);
    let mut with = WithClause::new();
    with.cte(projection_cte(&columns, slot_exprs(entities), ProjectedWrite::Update))
        .cte(
            CommonTableExpression::new()
                .table_name(Stamped)
                .columns(anchor_columns())
                .query(update_anchor(target, *accepted_at))
                .to_owned(),
        )
        .cte(
            CommonTableExpression::new()
                .table_name(Ents)
                .query(
                    Query::select()
                        .columns([Entities::EntityKey, Entities::Id])
                        .from(Stamped)
                        .and_where(Expr::col(LatestInstant).is_null())
                        .take(),
                )
                .to_owned(),
        )
        .cte(
            CommonTableExpression::new()
                .table_name(Srch)
                .columns([
                    EntitySearch::EntityKey.into_iden(),
                    Entities::Id.into_iden(),
                    SearchImage::OldTypes.into_iden(),
                    SearchImage::NewTypes.into_iden(),
                    SearchImage::OldInstanceNames.into_iden(),
                    SearchImage::NewInstanceNames.into_iden(),
                    SearchImage::OldInstanceKinds.into_iden(),
                    SearchImage::NewInstanceKinds.into_iden(),
                ])
                .query(search_rewrite(target))
                .to_owned(),
        )
        .cte(CommonTableExpression::new().table_name(Unflagged).query(dropped.cleared).to_owned())
        .cte(CommonTableExpression::new().table_name(Strays).query(dropped.deleted).to_owned())
        .cte(CommonTableExpression::new().table_name(Mbrs).query(added_memberships(target)?).to_owned())
        .cte(CommonTableExpression::new().table_name(Relocated).query(relocated(target)).to_owned())
        .cte(CommonTableExpression::new().table_name(Located).query(first_location(target)?).to_owned())
        .cte(instances_cte(instances.arrays()))
        .cte(grains_cte(moved))
        .cte(
            CommonTableExpression::new()
                .table_name(Gone)
                .query(vanished_rows(target, Ents, cast(overwritten, PostgresType::TextArray)))
                .to_owned(),
        )
        .cte(removed)
        .cte(CommonTableExpression::new().table_name(Dropped).query(deletion).to_owned())
        .cte(CommonTableExpression::new().table_name(Moved).query(moved_rows(target, Ents)).to_owned())
        .cte(CommonTableExpression::new().table_name(Attrs).query(rewritten_rows(target, Ents)).to_owned())
        .cte(CommonTableExpression::new().table_name(Added).query(added_rows(target, Ents)?).to_owned());
    match counted {
        CountedMembers::MayChange => {
            for census in CensusStatements::of(target, Srch, CensusChange::Replaced)?.ctes() {
                with.cte(census);
            }
        }
        CountedMembers::AsStored => {}
    }
    let statement = with.query(
        Query::select()
            .column(Entities::Id)
            .expr(now())
            .columns(answered_columns())
            .from(Stamped)
            .take(),
    );

    let statement = with_dropped_using(with_removals_alias(with_grains_alias(with_instances_alias(with_staged_alias(
        UnnestAliased::new(statement),
        &columns,
    )))));
    Ok(statement)
}

impl EntityRepository {
    /// Write every entity in `entities` whose expectation still holds and that
    /// holds no instant later than `accepted_at`, its attribute instances
    /// edited as `rows` and `grains` stage it, returning the entities actually
    /// written with the instant of the transaction that wrote them, and every
    /// entity refused for holding a later instant, with that instant. A
    /// written entity staged as establishing has its Temporal Evolution set
    /// beside its current state ([`entity_update_statement`]), and comes back
    /// with the evolution its row held.
    ///
    /// `expected` is positionally aligned with `entities`. A `None` entry
    /// writes its Entity whatever version it stands at, and is sound only
    /// where the caller holds the Entity's identity row lock from a statement
    /// before this one: the statement probes and inserts the attribute and
    /// location rows without locking them, so without an expected version for
    /// the anchor to compare, only that lock makes the statement's snapshot
    /// hold every write of the Entity committed before it and keeps every
    /// other writer off its rows until the transaction ends.
    ///
    /// # Errors
    ///
    /// Returns [`ContextStoreError`] when the expectation slice is not the same
    /// length as `entities`, when an entity carries no type, when the update
    /// statement cannot be built, when the statement fails, or when a returned
    /// identifier is not a valid URI.
    pub async fn save_batch_in_tx(
        tx: &mut Transaction<'_, Postgres>,
        target: &ContextTarget,
        entities: &PreparedEntityColumns,
        rows: StagedRows<'_>,
        grains: StagedGrains<'_>,
        expected: &[Option<EntityVersion>],
        accepted_at: DateTime<Utc>,
    ) -> Result<WrittenStates, ContextStoreError> {
        if entities.ids.is_empty() {
            return Ok(WrittenStates::none());
        }
        if expected.len() != entities.ids.len() {
            return Err(StoreInvariant::ExpectationCount {
                write: GuardedEntityWrite::Update,
                expectations: expected.len(),
                rows: entities.ids.len(),
            }
            .into());
        }
        types_present(entities)?;

        let rows = entity_update_statement(target, entities, rows, grains, expected, accepted_at)?
            .into_query_as::<UpdatedRow>()
            .fetch_all(&mut **tx);
        let rows = observe_statement(ObservedStatement::EntityUpdate, rows).await.map_err(entity_write_failure)?;
        written_states(rows)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        current_attribute::{staged_grains::StagedGrains, staged_rows::StagedRows, staging::staged_columns},
        entity::{
            census::counted_members::CountedMembers,
            params::PreparedEntityColumns,
            write::{placeholders, search_rewrite::search_rewrite, staging::update_staging_columns, update::entity_update_statement},
        },
        statement_text::text_of_query,
    };
    use andromeda_architecture_checks::assert_named_snapshot;
    use andromeda_context_space::{context_target::ContextTarget, snapshot_key::SnapshotKey, snapshot_target::SnapshotTarget};
    use andromeda_postgresql_seaquery::{assert_statement_snapshot, statement_snapshot::laid_out};
    use chrono::{DateTime, Utc};
    use std::collections::BTreeSet;

    /// The instant every rendered update is accepted at.
    fn accepted_at() -> DateTime<Utc> {
        "2026-01-01T00:00:00Z".parse().expect("a valid instant")
    }

    /// The rendered update of no entity on `target`, stating nothing of the
    /// members the census counts.
    fn update_on(target: &ContextTarget) -> String {
        update_stating(target, PreparedEntityColumns::with_capacity(0).counted_members)
    }

    /// The rendered update of no entity on `target`, its batch stating
    /// `counted`.
    fn update_stating(target: &ContextTarget, counted: CountedMembers) -> String {
        let mut entities = PreparedEntityColumns::with_capacity(0);
        entities.counted_members = counted;
        let entities = entities;
        text_of_query(
            entity_update_statement(target, &entities, StagedRows::default(), StagedGrains::default(), &[], accepted_at())
                .expect("the fixed update builds")
                .into_query(),
        )
    }

    fn update() -> String {
        update_on(&ContextTarget::Live)
    }

    /// A Snapshot branch's update lands in the Snapshot's own schema, every
    /// relation it reads and writes, the location row among them.
    #[test]
    fn a_snapshot_update_names_the_branch_schema() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        assert_named_snapshot!("entity-update-a-snapshot-update-names-the-branch-schema", laid_out(&update_on(&snapshot)));
    }

    #[test]
    fn the_update_binds_contiguous_placeholders() {
        let sql = update();
        // The write instant binds once as the stamp and once in the refusal
        // each of the four columns of the current state tests, and once in
        // the refusal each of the three evolution columns tests and once as
        // each of the two proposed evolution instants. The moved grains bind
        // their five columns and the overwritten Entities one array, and the
        // removal groups bind their four columns and the dataset keys they
        // bound.
        let binds = update_staging_columns().len() + staged_columns().len() + 5 + 5 + 5 + 1 + 4 + 1;
        pretty_assertions::assert_eq!(
            placeholders(&sql),
            (1..=u32::try_from(binds).expect("a small count")).collect::<BTreeSet<u32>>()
        );
        assert!(
            !sql.to_lowercase().contains("ordinality"),
            "no row is paired by its position in the batch: {sql}"
        );
    }

    /// A Snapshot branch's anchor refuses as the live branch's does.
    #[test]
    fn a_snapshot_anchor_reads_its_own_identity_rows() {
        let key = SnapshotKey::try_from(5).expect("positive key");
        let snapshot = ContextTarget::Snapshot(SnapshotTarget::staging(key, "urn:ngsi-ld:Snapshot:s".parse().expect("valid snapshot uri")));
        let sql = update_on(&snapshot);
        assert!(
            sql.contains(r#"GREATEST("entities"."modified_at", "entities"."evolution_modified_at", "entities"."deleted_or_queued_at") > $"#),
            "{sql}"
        );
    }

    /// The attribute instances are written as each entity's edit stages
    /// them, each row and grain paired with its entity by identifier and only
    /// for an entity the anchor wrote: staged rows upserted, moved rows given
    /// their ordinal, removed grains deleted, and an overwritten entity's
    /// unstated grains deleted.
    #[test]
    fn the_update_writes_the_edit_of_every_written_entity() {
        assert_named_snapshot!("entity-update-the-update-writes-the-edit-of-every-written-entity", laid_out(&update()));
    }

    /// The batch's rows and grains find their entity by identifier, never by
    /// position, so the statement's binds do not grow with the batch and no
    /// plan depends on its size.
    #[test]
    fn a_batch_pairs_rows_by_entity_id() {
        let sql = update();
        assert!(!sql.to_lowercase().contains("ordinality"), "{sql}");
        assert!(sql.contains(r#""grains"."id" = "ents"."id""#), "{sql}");
        assert!(sql.contains(r#""k"."id" = "ents"."id""#), "{sql}");
        assert!(sql.contains(r#""instances"."id" = "ents"."id""#), "{sql}");
    }

    /// Only the default `location` is hoisted; every other `GeoProperty` is
    /// matched through its attribute instance rows.
    #[test]
    fn the_update_hoists_no_space_geometry() {
        let sql = update();
        assert!(!sql.contains("observation_space"), "{sql}");
        assert!(!sql.contains("operation_space"), "{sql}");
    }

    /// Each of the six search columns is written and guarded, and nothing a
    /// move changes is among them, so a move leaves the search row alone.
    #[test]
    fn the_search_row_is_rewritten_only_where_a_projected_column_differs() {
        assert_statement_snapshot!(
            "entity-update-the-search-row-is-rewritten-only-where-a-projected-column-differs",
            search_rewrite(&ContextTarget::Live)
        );
    }

    /// Both expiries follow the state just written (clause 4.22): an update
    /// whose state dropped the entity's `expiresAt` clears the column, so the
    /// expiry sweep never deletes the entity at an instant its own state no
    /// longer asks for.
    #[test]
    fn the_anchor_replaces_both_expiries_with_the_written_states() {
        let sql = update();
        assert!(
            !sql.contains(r#"COALESCE("proj"."expires_at""#),
            "a dropped expiry must not fall back to the stored one: {sql}"
        );
        assert!(!sql.contains(r#"SET "id""#), "the identity is never rewritten: {sql}");
    }

    /// Clause 4.17 selects on membership, so an update that changes an
    /// Entity's types moves its membership rows in the same statement, from
    /// the images the search write returned.
    #[test]
    fn a_type_change_moves_the_type_memberships_in_the_same_statement() {
        let sql = update();
        assert!(sql.contains(r#""strays" AS (DELETE FROM "entity_type_members""#), "{sql}");
        assert!(sql.contains(r#""mbrs" AS (INSERT INTO "entity_type_members""#), "{sql}");
        pretty_assertions::assert_eq!(
            sql.matches(r#"JOIN "entity_search""#).count(),
            0,
            "no sibling reads the search relation's snapshot: {sql}"
        );
    }

    /// The search write returns both images of every row it rewrote, and the
    /// census counts the difference of the rows whose types or instances
    /// changed.
    #[test]
    fn the_search_write_returns_both_images_and_the_census_reads_them() {
        let sql = update();
        assert!(
            sql.contains(r#"RETURNING "entity_search"."entity_key", "ents"."id", "old"."entity_type_name_keys", "new"."entity_type_name_keys", "old"."attribute_instance_name_keys", "new"."attribute_instance_name_keys", "old"."attribute_instance_kinds", "new"."attribute_instance_kinds")"#),
            "{sql}"
        );
        assert!(sql.contains(r#""census_shapes" AS (SELECT"#), "{sql}");
        for ledger in [
            "entity_type_census",
            "entity_type_attribute_census",
            "attribute_census",
            "entity_type_carrier_census",
        ] {
            assert!(sql.contains(&format!(r#"INSERT INTO "{ledger}""#)), "{ledger}: {sql}");
        }
    }

    /// A batch that keeps every member the census counts carries no census
    /// part and binds what a counting one binds; the two are rendered and
    /// cached apart.
    #[test]
    fn an_update_keeping_the_counted_members_carries_no_census() {
        let kept = update_stating(&ContextTarget::Live, CountedMembers::AsStored);
        assert!(!kept.contains("census"), "{kept}");
        let counting = update();
        assert!(counting.contains(r#""census_shapes" AS (SELECT"#), "{counting}");
        pretty_assertions::assert_eq!(placeholders(&kept), placeholders(&counting));
    }

    #[test]
    fn the_projection_validates_the_hoisted_geometry_and_repairs_each_instance_geometry_once() {
        let sql = update();
        pretty_assertions::assert_eq!(sql.matches("ST_MakeValid").count(), 2, "{sql}");
        assert!(sql.contains(r#"ST_MakeValid(ST_GeomFromEWKB("d"."loc"))"#), "{sql}");
        assert!(sql.contains(r#"(CASE WHEN (ST_IsValid(ST_GeomFromEWKB("r"."value_geometry"))) THEN NULL ELSE ST_MakeValid(ST_GeomFromEWKB("r"."value_geometry")) END) AS "value_geometry_valid""#), "{sql}");
        assert!(sql.starts_with(r#"WITH "proj" AS ("#), "{sql}");
    }
}
