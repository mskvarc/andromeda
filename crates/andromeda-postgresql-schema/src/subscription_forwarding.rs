//! The relations the distributed subscription side keeps (clause 5.8.1.4).

use sea_query::Iden;

/// The tenant-scoped `subscription_companions` table: a local subscription and
/// the companion registration subscription mirroring it.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionCompanions {
    /// Table name: `subscription_companions`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// The `subscriptions(subscription_key)` of the minted companion
    /// registration subscription.
    CompanionSubscriptionKey,
}

/// The tenant-scoped `subscription_companion_redirects` table, holding each
/// companion owed the current receiver, with the instant its update is next
/// due. A companion without a row notifies that receiver.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionCompanionRedirects {
    /// Table name: `subscription_companion_redirects`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription
    /// whose companion owes the update.
    LocalSubscriptionKey,
    /// When the companion's update to the current receiver is next due.
    RedirectDueAt,
}

/// The tenant-scoped `forwarded_subscriptions` table: the reduced copy of a
/// local subscription placed at one registration's context source.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptions {
    /// Table name: `forwarded_subscriptions`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// The registration whose source holds the copy.
    RegistrationId,
    /// The identifier of the copy at the source.
    RemoteSubscriptionId,
}

/// The tenant-scoped `forwarded_subscription_redirects` table, holding each
/// copy owed an update, because it names an earlier receiver or because its
/// source gave no verdict on an update of the local subscription, with the
/// instant the update is next due. A copy without a row notifies the current
/// receiver and carries the subscription as it stands.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptionRedirects {
    /// Table name: `forwarded_subscription_redirects`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// When the copy's update is next due.
    RedirectDueAt,
    /// The registration whose source holds the copy.
    RegistrationId,
}

/// The tenant-scoped `subscription_receiver` table: the one row naming the
/// receiver the companions and copies notify, but those owed it.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionReceiver {
    /// Table name: `subscription_receiver`
    Table,
    /// The key that keeps the table to one row.
    Singleton,
    /// The receiver adopted last.
    Receiver,
}

/// The tenant-scoped `forwarded_subscription_claims` table, holding the
/// placement of a copy whose source has not answered yet, with the instant
/// its lease ends. A copy without a row is settled.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptionClaims {
    /// Table name `forwarded_subscription_claims`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// The instant the lease of the placement holding the claim ends.
    LeaseUntil,
    /// The registration whose source the copy is placed at.
    RegistrationId,
}

/// The platform `forwarded_subscription_routes` table: every minted
/// subscription identifier and the tenant it belongs to.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptionRoutes {
    /// Table name: `forwarded_subscription_routes`
    Table,
    /// The minted subscription identifier.
    MintedSubscriptionId,
    /// The owning tenant's `tenants(tenant_key)` surrogate, the unnamed default included.
    TenantKey,
}

#[cfg(test)]
mod tests {
    use crate::subscription_forwarding::{
        ForwardedSubscriptionClaims,
        ForwardedSubscriptionRedirects,
        ForwardedSubscriptionRoutes,
        ForwardedSubscriptions,
        SubscriptionCompanionRedirects,
        SubscriptionCompanions,
        SubscriptionReceiver,
    };
    use pretty_assertions::assert_eq;
    use sea_query::Iden;

    #[test]
    fn relation_and_column_names() {
        assert_eq!(SubscriptionCompanions::Table.to_string(), "subscription_companions");
        assert_eq!(SubscriptionCompanions::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(SubscriptionCompanions::CompanionSubscriptionKey.to_string(), "companion_subscription_key");
        assert_eq!(ForwardedSubscriptions::Table.to_string(), "forwarded_subscriptions");
        assert_eq!(ForwardedSubscriptions::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(ForwardedSubscriptions::RemoteSubscriptionId.to_string(), "remote_subscription_id");
        assert_eq!(ForwardedSubscriptionRedirects::Table.to_string(), "forwarded_subscription_redirects");
        assert_eq!(ForwardedSubscriptionRedirects::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(ForwardedSubscriptionRedirects::RedirectDueAt.to_string(), "redirect_due_at");
        assert_eq!(ForwardedSubscriptionRedirects::RegistrationId.to_string(), "registration_id");
        assert_eq!(SubscriptionCompanionRedirects::Table.to_string(), "subscription_companion_redirects");
        assert_eq!(SubscriptionCompanionRedirects::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(SubscriptionCompanionRedirects::RedirectDueAt.to_string(), "redirect_due_at");
        assert_eq!(SubscriptionReceiver::Table.to_string(), "subscription_receiver");
        assert_eq!(SubscriptionReceiver::Singleton.to_string(), "singleton");
        assert_eq!(SubscriptionReceiver::Receiver.to_string(), "receiver");
        assert_eq!(ForwardedSubscriptionClaims::Table.to_string(), "forwarded_subscription_claims");
        assert_eq!(ForwardedSubscriptionClaims::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(ForwardedSubscriptionClaims::LeaseUntil.to_string(), "lease_until");
        assert_eq!(ForwardedSubscriptionClaims::RegistrationId.to_string(), "registration_id");
        assert_eq!(ForwardedSubscriptionRoutes::Table.to_string(), "forwarded_subscription_routes");
        assert_eq!(ForwardedSubscriptionRoutes::MintedSubscriptionId.to_string(), "minted_subscription_id");
        assert_eq!(ForwardedSubscriptionRoutes::TenantKey.to_string(), "tenant_key");
    }
}
