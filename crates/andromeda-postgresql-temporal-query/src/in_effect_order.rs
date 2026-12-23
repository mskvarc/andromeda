//! Which of the instances of an attribute is in effect at an instant.
//!
//! Each dataset of an attribute has one instance standing at an instant: the
//! latest one placed not after it. A deletion is an instance like any other, so
//! it ends the value of its dataset, and the instances of the other datasets stay
//! current beside it (clause 4.5.5.1). An instance is placed at its instant on the
//! axis of the query, and a deletion carrying none there at the instant it was
//! deleted, as the removal of a Scope is.
//!
//! In effect is the one of the standing instances placed last that has a value.
//! Several instances may be placed at one instant, and which of them counts is
//! told by what they hold:
//!
//! 1. of several datasets, the default instance before one of a named dataset,
//!    and the datasets in the order of their identifiers, in which an answer lists
//!    them;
//! 2. of one dataset, the one modified last, which clause 4.5.5.3 leaves standing
//!    where no `observedAt` tells two versions apart;
//! 3. of two modified at once, the one whose value comes first;
//! 4. of two holding one value, the one whose `instanceId` comes first, which
//!    matters to a key that reads a member beside the value.
//!
//! Neither the write a row was recorded by nor the instant it was recorded at
//! orders anything: a staged row has those of its staging. So the instances this
//! broker reads name the same group whether they are held in one part or in
//! several. Of a Context Source it reads the latest instance before the window
//! alone. Where one request wrote several of one dataset at that instant, the
//! source chooses the one it answers, and it may choose another.

use andromeda_postgresql_schema::temporal::AttributeHistory;
use andromeda_postgresql_stored_form::{history_grain::HistoryGrain, tombstone::carries_a_value};
use andromeda_postgresql_stored_values::value_placement::ValueField;
use sea_query::{Alias, Asterisk, Expr, Func, IntoIden, NullOrdering, Order, Query, SelectStatement, SimpleExpr};
use strum::IntoEnumIterator;

/// Where the instance under `row` is placed on `axis`, SQL `NULL` where it has no
/// place there.
#[must_use]
pub fn placed_on(row: impl IntoIden, axis: AttributeHistory) -> SimpleExpr {
    let row = row.into_iden();
    Func::coalesce([Expr::col((row.clone(), axis)), Expr::col((row, AttributeHistory::DeletedAt))]).into()
}

/// The one of the instances `earlier` reads under `row` that is in effect on
/// `axis` after all of them, no row when none is. `earlier` projects nothing, and
/// the answer reads its columns under `row` and projects nothing either.
///
/// Every key is a column of the row, so the ones after the first are compared
/// only between instances of one instant. The grain key of the default instance is
/// the empty string, which sorts before every identifier. A geometry orders
/// nothing: it names no group, so two of them are refused alike.
pub(crate) fn in_effect_among(mut earlier: SelectStatement, row: &Alias, axis: AttributeHistory) -> SelectStatement {
    let value_columns = ValueField::iter()
        .filter(|field| match field {
            ValueField::Number | ValueField::String | ValueField::Boolean | ValueField::DateTime | ValueField::Uri | ValueField::Object => true,
            ValueField::Geometry => false,
        })
        .map(ValueField::in_history);
    let identity = [AttributeHistory::GeneratedInstanceId, AttributeHistory::VerbatimInstanceId];
    earlier
        .column((row.clone(), Asterisk))
        .distinct_on([(row.clone(), HistoryGrain::DatasetKey)])
        .order_by((row.clone(), HistoryGrain::DatasetKey), Order::Asc)
        .order_by_expr(placed_on(row.clone(), axis), Order::Desc)
        .order_by_with_nulls((row.clone(), AttributeHistory::ModifiedAt), Order::Desc, NullOrdering::Last);
    for column in value_columns.chain(identity) {
        earlier.order_by_with_nulls((row.clone(), column), Order::Asc, NullOrdering::Last);
    }
    let mut in_effect = Query::select();
    in_effect
        .from_subquery(earlier, row.clone())
        .and_where(carries_a_value(row.clone()))
        .order_by_expr(placed_on(row.clone(), axis), Order::Desc)
        .order_by((row.clone(), HistoryGrain::DatasetKey), Order::Asc)
        .limit(1);
    in_effect
}

#[cfg(test)]
mod tests {
    use crate::in_effect_order::in_effect_among;
    use andromeda_postgresql_schema::temporal::AttributeHistory;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Asterisk, Query};

    /// A deletion ends its own dataset alone, so it is left out only once each
    /// dataset has its latest instance. Nothing the staging of a merged Entity
    /// gives a row of its own orders the instances, so an Entity in parts has the
    /// key it has in one.
    #[test]
    fn the_latest_instance_of_each_dataset_stands_and_the_last_one_with_a_value_is_in_effect() {
        let row = Alias::new("ahk0");
        let earlier = Query::select().from_as(Alias::new("rows"), row.clone()).to_owned();
        let in_effect = in_effect_among(earlier, &row, AttributeHistory::ObservedAt).column(Asterisk).to_owned();
        assert_statement_snapshot!(
            "in-effect-order-the-latest-instance-of-each-dataset-stands-and-the-last-one-with-a-value-is-in-effect",
            in_effect
        );
    }
}
