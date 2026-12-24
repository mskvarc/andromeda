//! Finding the history rows an instance may be another version or a restatement
//! of, by its `instanceId` or by what dates it (clauses 4.5.5.3 and 4.5.7).
//!
//! An `instanceId` is stored in one of two columns, and what dates an instance is
//! the first of four it carries, so a search is one condition for each column it
//! reads. An instant is looked for among the rows of the Attribute it dates an
//! instance of: a holder that reports many Attributes at once gives them all one. The caller joins them: into one filter over rows that are read whole, or
//! into one read for each, which PostgreSQL answers through the index over the
//! column. It reads a whole stream for the filter where nothing says how many
//! rows each half of it admits.

use andromeda_ngsi_ld_entity::document::instance_document::restatement::InstanceMoment;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, instance_identity::InstanceIdentity, time_prop::TimeProp};
use andromeda_postgresql_query::history_source::{HistoryBranch, HistoryOf, attribute_rows::attribute_rows, axis::axis_order};
use andromeda_postgresql_schema::{name_dictionary::AttributeNames, temporal::AttributeHistory};
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::resolved_names::ResolvedNames;
use andromeda_postgresql_temporal_query::alias::{Ah, An};
use chrono::{DateTime, Utc};
use sea_query::{Alias, Condition, Expr, ExprTrait, JoinType, Query, SelectStatement, SimpleExpr};
use std::collections::{HashMap, HashSet};

/// The columns that name one history row: its write clock, its write, and its
/// place in the write.
const ROW_NAME: [AttributeHistory; 3] = [AttributeHistory::RecordedAt, AttributeHistory::WriteId, AttributeHistory::WriteOrdinal];

/// Whether a column holds one of the values an array binds, `(column, array)`.
pub(crate) type Membership = fn(SimpleExpr, SimpleExpr) -> SimpleExpr;

/// The moments looked for on one Temporal Property: the Attribute of each and,
/// at the same place, the instant that dates it.
pub(crate) struct SoughtMoments {
    /// The dictionary keys of the Attributes.
    pub(crate) attributes: Vec<i32>,
    /// The instants.
    pub(crate) instants: Vec<DateTime<Utc>>,
}

/// Whether a row under [`Ah`] that stands at the instant given may be of one of
/// the moments given. A row of none of them may be admitted beside the others.
pub(crate) type MomentMembership = fn(SimpleExpr, SoughtMoments) -> SimpleExpr;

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
/// be, one for each Temporal Property that dates any of them. An Attribute
/// `keys` holds no key of has no row.
///
/// A row that carries an earlier dating property is of another moment. One dated
/// by `createdAt` may carry a `modifiedAt` all the same, which the branch of a
/// Snapshot gives an instance answered without.
pub(crate) fn moment_conditions(
    dated: &HashMap<AttributeName, HashSet<(TimeProp, DateTime<Utc>)>>,
    keys: &ResolvedNames<AttributeName>,
    among: MomentMembership,
) -> Vec<Condition> {
    let mut without_an_earlier = Condition::all();
    let mut conditions = Vec::new();
    for timeproperty in InstanceMoment::DATING_ORDER {
        let (attributes, instants): (Vec<i32>, Vec<DateTime<Utc>>) = dated
            .iter()
            .filter_map(|(name, instants)| Some((keys.get(name)?, instants)))
            .flat_map(|(key, instants)| instants.iter().map(move |dated| (key.get(), dated)))
            .filter(|(_, (property, _))| *property == timeproperty)
            .map(|(key, (_, instant))| (key, *instant))
            .unzip();
        if !attributes.is_empty() {
            let moments = SoughtMoments { attributes, instants };
            // clone: each property is read where none before it dates the row
            conditions.push(without_an_earlier.clone().add(among(axis_order(Ah, timeproperty), moments)));
        }
        if timeproperty != TimeProp::Modified {
            without_an_earlier = without_an_earlier.add(axis_order(Ah, timeproperty).is_null());
        }
    }
    conditions
}

/// The rows of the Evolution `of` names that `condition` admits under [`Ah`], with
/// what names each, its Attribute and `datasetId`, and what orders the versions of
/// an instance.
pub(crate) fn version_rows(branch: &HistoryBranch, of: &HistoryOf, condition: Condition) -> SelectStatement {
    Query::select()
        .columns(ROW_NAME.map(|column| (Ah, column)))
        .expr_as(Expr::col((An, AttributeNames::Name)), Alias::new("attribute_name"))
        .column((Ah, HistoryGrain::DatasetKey))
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
