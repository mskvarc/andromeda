//! Finding the history rows an instance may be another version or a restatement
//! of, by its `instanceId` or by what dates it (clauses 4.5.5.3 and 4.5.7).
//!
//! An `instanceId` is stored in one of two columns, and what dates an instance is
//! the first of four it carries, so a search is one condition for each column it
//! reads. The caller joins them: into one filter over rows that are read whole, or
//! into one read for each, which PostgreSQL answers through the index over the
//! column. It reads a whole stream for the filter where nothing says how many
//! rows each half of it admits.

use andromeda_ngsi_ld_lexicon::{instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, axis::axis_order};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_temporal_query::alias::{Ah, An};
use chrono::{DateTime, Utc};
use sea_query::{Alias, Condition, Expr, ExprTrait, JoinType, Query, SelectStatement, SimpleExpr};
use std::collections::HashSet;

/// The Temporal Properties a moment is dated by, the first an instance carries
/// before the others.
const DATING_ORDER: [TimeProp; 4] = [TimeProp::Observed, TimeProp::Deleted, TimeProp::Modified, TimeProp::Created];

/// The columns that name one history row: its write clock, its write, and its
/// place in the write.
const ROW_NAME: [AttributeHistory; 3] = [AttributeHistory::RecordedAt, AttributeHistory::WriteId, AttributeHistory::WriteOrdinal];

/// Whether a column holds one of the values an array binds, `(column, array)`.
pub(crate) type Membership = fn(SimpleExpr, SimpleExpr) -> SimpleExpr;

/// The conditions on a row under [`Ah`] that holds one of `identities` as its
/// `instanceId`, one for each column any of them is stored in.
pub(crate) fn identity_conditions(identities: Vec<InstanceIdentity>, among: Membership) -> Vec<Condition> {
    let (mut generated, mut verbatim) = (Vec::new(), Vec::new());
    for identity in identities {
        match identity {
            InstanceIdentity::Generated(uuid) => generated.push(uuid),
            InstanceIdentity::Verbatim(identifier) => verbatim.push(identifier.to_string()),
        }
    }
    let named = |column: AttributeHistory, values: SimpleExpr| Condition::all().add(among(Expr::col((Ah, column)), values));
    [
        (!generated.is_empty()).then(|| named(AttributeHistory::GeneratedInstanceId, Expr::val(generated))),
        (!verbatim.is_empty()).then(|| named(AttributeHistory::VerbatimInstanceId, Expr::val(verbatim))),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The conditions on a row under [`Ah`] an instance dated as one of `dated` may
/// be, one for each Temporal Property that dates any of them.
///
/// A row that carries an earlier dating property is of another moment. One dated
/// by `createdAt` may carry a `modifiedAt` all the same, which the branch of a
/// Snapshot gives an instance answered without.
pub(crate) fn moment_conditions(dated: &HashSet<(TimeProp, DateTime<Utc>)>, among: Membership) -> Vec<Condition> {
    let mut without_an_earlier = Condition::all();
    let mut conditions = Vec::new();
    for timeproperty in DATING_ORDER {
        let instants: Vec<DateTime<Utc>> = dated
            .iter()
            .filter(|(property, _)| *property == timeproperty)
            .map(|(_, instant)| *instant)
            .collect();
        if !instants.is_empty() {
            // clone: each property is read where none before it dates the row
            conditions.push(without_an_earlier.clone().add(among(axis_order(Ah, timeproperty), Expr::val(instants))));
        }
        if timeproperty != TimeProp::Modified {
            without_an_earlier = without_an_earlier.add(axis_order(Ah, timeproperty).is_null());
        }
    }
    conditions
}

/// The rows of the Evolution `of` names that `condition` admits under [`Ah`], with
/// what names each and what orders the versions of an instance.
pub(crate) fn version_rows(branch: &HistoryBranch, of: &HistoryOf, condition: Condition) -> SelectStatement {
    Query::select()
        .columns(ROW_NAME.map(|column| (Ah, column)))
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .columns(
            [
                AttributeHistory::ObservedAt,
                AttributeHistory::ModifiedAt,
                AttributeHistory::GeneratedInstanceId,
                AttributeHistory::VerbatimInstanceId,
            ]
            .map(|column| (Ah, column)),
        )
        .from(attribute_rows(branch, of, Ah))
        .join_as(
            JoinType::Join,
            AttributeNames::Table,
            An,
            Expr::col((An, AttributeNames::AttributeNameKey)).equals((Ah, HistoryGrain::AttributeNameKey)),
        )
        .cond_where(condition)
        .take()
}
