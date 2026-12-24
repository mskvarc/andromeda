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
use andromeda_postgresql_stored_form::history_grain::HistoryGrain;
use andromeda_postgresql_stored_values::value_placement::ValueField;
use sea_query::{DynIden, Expr, Func, Iden, IntoIden, NullOrdering, Order, SelectStatement, SimpleExpr};
use strum::IntoEnumIterator;

/// Column `placed_at`: where an instance is placed.
#[derive(Iden, Clone, Copy)]
#[iden = "placed_at"]
pub(crate) struct PlacedAt;

/// Column `has_value`: whether an instance has a value, which a deletion has not.
#[derive(Iden, Clone, Copy)]
#[iden = "has_value"]
pub(crate) struct HasValue;

/// Where the instance under `row` is placed on `axis`, SQL `NULL` where it has no
/// place there.
pub(crate) fn placed_on(row: impl IntoIden, axis: AttributeHistory) -> SimpleExpr {
    let row = row.into_iden();
    Func::coalesce([Expr::col((row.clone(), axis)), Expr::col((row, AttributeHistory::DeletedAt))]).into()
}

/// Order the instances of one dataset under `row` so that the one that stands
/// after all of them on `axis` comes first.
///
/// Every key is a column of the row, so the ones after the first are compared
/// only between instances of one instant. A geometry orders nothing: it names no
/// group, so two of them are refused alike.
pub(crate) fn standing_first(instances: &mut SelectStatement, row: &DynIden, axis: AttributeHistory) {
    let value_columns = ValueField::iter()
        .filter(|field| match field {
            ValueField::Number | ValueField::String | ValueField::Boolean | ValueField::DateTime | ValueField::Uri | ValueField::Object => true,
            ValueField::Geometry => false,
        })
        .map(ValueField::in_history);
    let identity = [AttributeHistory::GeneratedInstanceId, AttributeHistory::VerbatimInstanceId];
    instances.order_by_expr(placed_on(row.clone(), axis), Order::Desc).order_by_with_nulls(
        (row.clone(), AttributeHistory::ModifiedAt),
        Order::Desc,
        NullOrdering::Last,
    );
    for column in value_columns.chain(identity) {
        instances.order_by_with_nulls((row.clone(), column), Order::Asc, NullOrdering::Last);
    }
}

/// Order the instances under `row`, each standing in its dataset and named by
/// [`PlacedAt`], [`HasValue`] and its dataset, so that the one in effect comes
/// first.
///
/// The grain key of the default instance is the empty string, which sorts before
/// every identifier.
pub(crate) fn in_effect_first(standing: &mut SelectStatement, row: impl IntoIden) {
    let row = row.into_iden();
    standing
        .order_by((row.clone(), HasValue), Order::Desc)
        .order_by((row.clone(), PlacedAt), Order::Desc)
        .order_by((row, HistoryGrain::DatasetKey), Order::Asc);
}

#[cfg(test)]
mod tests {
    use crate::in_effect_order::{in_effect_first, standing_first};
    use andromeda_postgresql_schema::temporal::AttributeHistory;
    use andromeda_postgresql_seaquery::assert_statement_snapshot;
    use sea_query::{Alias, Asterisk, IntoIden, Query, SelectStatement};

    fn instances() -> SelectStatement {
        Query::select().column(Asterisk).from(Alias::new("ahk")).to_owned()
    }

    /// Nothing the staging of a merged Entity gives a row of its own orders the
    /// instances, so an Entity in parts has the key it has in one.
    #[test]
    fn instances_of_one_dataset_are_told_apart_by_what_they_hold() {
        let mut instances = instances();
        standing_first(&mut instances, &Alias::new("ahk").into_iden(), AttributeHistory::ObservedAt);
        assert_statement_snapshot!("in-effect-order-instances-of-one-dataset-are-told-apart-by-what-they-hold", instances);
    }

    #[test]
    fn of_the_datasets_the_last_one_placed_with_a_value_is_in_effect() {
        let mut instances = instances();
        in_effect_first(&mut instances, Alias::new("ahk"));
        assert_statement_snapshot!("in-effect-order-of-the-datasets-the-last-one-placed-with-a-value-is-in-effect", instances);
    }
}
