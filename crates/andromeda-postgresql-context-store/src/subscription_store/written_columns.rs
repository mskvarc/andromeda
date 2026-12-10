//! The columns the create and the replacement of every subscription row write,
//! whichever family the subscription belongs to.
//!
//! An entity subscription and a context-source subscription store the same
//! Subscription datatype in one table, so both families write these columns
//! with the same values. A family's statements append the columns only that
//! family stores.

use crate::subscription_store::{
    conformance_text::stored_conformance,
    dataset_text::stored_dataset_ids,
    interned_attributes::InternedAttributeLists,
    json_document::json_document,
    status_code::stored_status,
    trigger_code::stored_trigger_list,
};
use andromeda_ngsi_ld_model::subscription::SubscriptionStatus;
use andromeda_ngsi_ld_query::filter::Filter;
use andromeda_postgresql_schema::subscriptions::Subscriptions;
use andromeda_subscription::{error::SubscriptionError, store::SubscriptionFields};
use iri_rs::IriBuf;
use sea_query::{Expr, SimpleExpr};

/// The columns every subscription create and replacement write, each with the
/// value it takes.
///
/// # Errors
///
/// Returns the persistence failure of a document that cannot be written as
/// JSON.
pub(super) fn written_columns(
    fields: &SubscriptionFields<'_>,
    interned: InternedAttributeLists,
    status: SubscriptionStatus,
) -> Result<Vec<(Subscriptions, SimpleExpr)>, SubscriptionError> {
    Ok(vec![
        (Subscriptions::SubscriptionName, Expr::val(fields.subscription_name)),
        (Subscriptions::Description, Expr::val(fields.description)),
        (Subscriptions::Entities, json_document(fields.entities)?),
        (Subscriptions::WatchedAttributes, Expr::val(interned.watched_attributes)),
        (Subscriptions::NotificationTriggers, Expr::val(stored_trigger_list(fields.notification_trigger))),
        (Subscriptions::TimeInterval, Expr::val(fields.time_interval)),
        (Subscriptions::Q, Expr::val(fields.q.map(ToString::to_string))),
        (Subscriptions::GeoQ, json_document(fields.geo_q)?),
        (Subscriptions::ScopeQ, Expr::val(fields.scope_q.map(ToString::to_string))),
        (Subscriptions::Csf, Expr::val(fields.csf.map(ToString::to_string))),
        (Subscriptions::ExpandValues, Expr::val(interned.expand_values)),
        (Subscriptions::JsonKeys, Expr::val(interned.json_keys)),
        (Subscriptions::DatasetIds, Expr::val(stored_dataset_ids(fields.dataset_id))),
        (Subscriptions::Notification, json_document(fields.notification)?),
        (Subscriptions::ExpiresAt, Expr::val(fields.expires_at)),
        (Subscriptions::Throttling, Expr::val(fields.throttling)),
        (Subscriptions::Status, Expr::val(stored_status(status).code())),
        (Subscriptions::Lang, Expr::val(fields.lang.map(ToString::to_string))),
        (Subscriptions::JsonldContext, Expr::val(fields.jsonld_context.map(IriBuf::as_str))),
        (Subscriptions::NgsildConformance, Expr::val(stored_conformance(fields.ngsild_conformance))),
        (Subscriptions::QWrittenMembers, Expr::val(fields.q.map(Filter::written_member_text))),
    ])
}

#[cfg(test)]
mod tests {
    use crate::subscription_store::{bare_fields_fixture::bare_fields, interned_attributes::InternedAttributeLists, written_columns::written_columns};
    use andromeda_ngsi_ld_model::subscription::SubscriptionStatus;
    use pretty_assertions::assert_eq;
    use sea_query::Iden;

    #[test]
    fn every_subscription_write_sets_exactly_the_columns_both_families_store() {
        let columns: Vec<String> = written_columns(&bare_fields(), InternedAttributeLists::default(), SubscriptionStatus::Active)
            .expect("the written columns build")
            .into_iter()
            .map(|(column, _)| column.to_string())
            .collect();
        assert_eq!(
            columns,
            [
                "subscription_name",
                "description",
                "entities",
                "watched_attributes",
                "notification_triggers",
                "time_interval",
                "q",
                "geo_q",
                "scope_q",
                "csf",
                "expand_values",
                "json_keys",
                "dataset_ids",
                "notification",
                "expires_at",
                "throttling",
                "status",
                "lang",
                "jsonld_context",
                "ngsild_conformance",
                "q_written_members",
            ]
        );
    }
}
