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
    /// When the companion was found linked without the context sources its
    /// subscription came through, NULL when those are recorded.
    OriginUnknownSince,
}

/// The tenant-scoped `subscription_encountered_sources` table: the context
/// sources a local subscription passed through on its way here. A subscription
/// without a row came through none.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionEncounteredSources {
    /// Table name: `subscription_encountered_sources`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// The hops of the `Via` chain that names them, in order, each as it is
    /// written without its comment.
    EncounteredSources,
}

/// The tenant-scoped `subscription_companion_redirects` table, holding each
/// local subscription whose companion is owed an update, or its creation, with
/// the instant it is next due. A companion whose subscription has no row mirrors
/// it as it stands and notifies the receiver adopted last.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionCompanionRedirects {
    /// Table name: `subscription_companion_redirects`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription
    /// whose companion is owed the update.
    LocalSubscriptionKey,
    /// Names the change the debt stands for. A later change replaces it.
    DebtKey,
    /// How often the update was put off.
    Postponements,
    /// When the companion's update is next due.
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
    /// The members the source may hold, by name, NULL when they are not known.
    HeldMembers,
}

/// The tenant-scoped `forwarded_subscription_redirects` table, holding each
/// copy owed an update, because its local subscription, its registration or the
/// placement terms changed since its source took it. The row is written in the
/// transaction of the change and removed once the source has taken a state at
/// least as late. A copy without a row, its placement confirmed or not, was sent
/// as the three stand.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptionRedirects {
    /// Table name: `forwarded_subscription_redirects`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// Names the change the debt stands for. A later change replaces it.
    DebtKey,
    /// How often the update was put off.
    Postponements,
    /// When the copy's update is next due, NULL while nothing the registration
    /// advertises brings the copy up to date.
    RedirectDueAt,
    /// The registration whose source holds the copy.
    RegistrationId,
}

/// The tenant-scoped `subscription_placement_terms` table: the one row holding
/// the settings the companions and copies are placed under, but those owed an
/// update to them, and how far they were owed it.
#[derive(Iden, Clone, Copy)]
pub enum SubscriptionPlacementTerms {
    /// Table name: `subscription_placement_terms`
    Table,
    /// The key that keeps the table to one row.
    Singleton,
    /// The highest key of a subscription when the terms were adopted.
    LastSubscriptionKey,
    /// The key of the last local subscription whose companion was owed the
    /// receiver, NULL once every one was.
    CompanionsOwedTo,
    /// The key of the local subscription of the last copy that was owed the
    /// terms, NULL once every one was.
    CopiesOwedTo,
    /// The registration of that copy, NULL before the first one.
    CopiesOwedToRegistrationId,
    /// What `splitEntities` defaulted to when the terms were adopted, NULL when
    /// the release that adopted them did not record it.
    IsSplitByDefault,
    /// Whether the terms are owed to every copy, or to those alone whose
    /// subscription leaves `splitEntities` out.
    IsOwedToEveryCopy,
    /// The receiver adopted last.
    Receiver,
}

/// The tenant-scoped `forwarded_subscription_placements` table, holding the
/// placement of a copy its source has not confirmed, with the instant its lease
/// ends. A copy without a row is settled.
#[derive(Iden, Clone, Copy)]
pub enum ForwardedSubscriptionPlacements {
    /// Table name `forwarded_subscription_placements`
    Table,
    /// The `subscriptions(subscription_key)` of the local entity subscription.
    LocalSubscriptionKey,
    /// The instant the lease of the placement holding the claim ends.
    LeaseUntil,
    /// When the source first refused the copy for a reason that can pass, NULL
    /// while it has not.
    RefusedSince,
    /// The debt the state the copy is first sent in settles, NULL when the
    /// recorded copy is the one being placed.
    DebtKey,
    /// How often the placement was put off.
    Postponements,
    /// The registration whose source the copy is placed at.
    RegistrationId,
    /// The identifier of the copy that takes the recorded one's place, NULL
    /// while the recorded copy is the one being placed.
    ReplacementSubscriptionId,
}

/// The `reconsidered_registrations` table: the registrations that were updated in
/// a member that decides on their copies.
#[derive(Debug, Iden, Clone, Copy)]
pub enum ReconsideredRegistrations {
    /// Table name `reconsidered_registrations`
    Table,
    /// The registration.
    RegistrationId,
}

/// The `registration_comparison` table: how far the companions were compared with
/// the registrations that may have started to match them.
#[derive(Debug, Iden, Clone, Copy)]
pub enum RegistrationComparison {
    /// Table name `registration_comparison`
    Table,
    /// The `modifiedAt` of the first registration written since the last walk
    /// began that may call for a copy, NULL while there is none.
    ChangedSince,
    /// The same instant for the walk under way, NULL while there is none.
    ComparingSince,
    /// The key of the last local subscription whose companion the walk under way
    /// has compared.
    ComparedTo,
    /// The highest key of a subscription when the walk under way began.
    LastSubscriptionKey,
    /// The key of the one row the table holds.
    Singleton,
}

/// The tenant-scoped `withdrawn_subscription_copies` table, holding each copy
/// that left the mappings and that its source has not confirmed the deletion
/// of.
#[derive(Iden, Clone, Copy)]
pub enum WithdrawnSubscriptionCopies {
    /// Table name: `withdrawn_subscription_copies`
    Table,
    /// The identifier of the copy at the source.
    RemoteSubscriptionId,
    /// The registration whose source holds the copy.
    RegistrationId,
    /// How often the source failed to delete the copy. A deletion that only waited
    /// is not counted.
    Postponements,
    /// When the copy's deletion is next due, NULL while its source takes none.
    WithdrawalDueAt,
    /// Until when what was sent under the copy's identifier may still reach the
    /// source: the end of the lease of its claim, and a minute after the withdrawal
    /// at most for a claim that was put off. NULL when nothing was on its way.
    MayArriveUntil,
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
        ForwardedSubscriptionPlacements,
        ForwardedSubscriptionRedirects,
        ForwardedSubscriptionRoutes,
        ForwardedSubscriptions,
        ReconsideredRegistrations,
        RegistrationComparison,
        SubscriptionCompanionRedirects,
        SubscriptionCompanions,
        SubscriptionEncounteredSources,
        SubscriptionPlacementTerms,
        WithdrawnSubscriptionCopies,
    };
    use pretty_assertions::assert_eq;
    use sea_query::Iden;

    #[test]
    fn relation_and_column_names() {
        assert_eq!(SubscriptionCompanions::Table.to_string(), "subscription_companions");
        assert_eq!(SubscriptionCompanions::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(SubscriptionCompanions::CompanionSubscriptionKey.to_string(), "companion_subscription_key");
        assert_eq!(SubscriptionCompanions::OriginUnknownSince.to_string(), "origin_unknown_since");
        assert_eq!(ForwardedSubscriptionPlacements::DebtKey.to_string(), "debt_key");
        assert_eq!(SubscriptionEncounteredSources::Table.to_string(), "subscription_encountered_sources");
        assert_eq!(SubscriptionEncounteredSources::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(SubscriptionEncounteredSources::EncounteredSources.to_string(), "encountered_sources");
        assert_eq!(ForwardedSubscriptions::HeldMembers.to_string(), "held_members");
        assert_eq!(ForwardedSubscriptionRedirects::DebtKey.to_string(), "debt_key");
        assert_eq!(ForwardedSubscriptionRedirects::Postponements.to_string(), "postponements");
        assert_eq!(SubscriptionCompanionRedirects::DebtKey.to_string(), "debt_key");
        assert_eq!(SubscriptionCompanionRedirects::Postponements.to_string(), "postponements");
        assert_eq!(ForwardedSubscriptionPlacements::Postponements.to_string(), "postponements");
        assert_eq!(
            ForwardedSubscriptionPlacements::ReplacementSubscriptionId.to_string(),
            "replacement_subscription_id"
        );
        assert_eq!(ReconsideredRegistrations::Table.to_string(), "reconsidered_registrations");
        assert_eq!(ReconsideredRegistrations::RegistrationId.to_string(), "registration_id");
        assert_eq!(RegistrationComparison::Table.to_string(), "registration_comparison");
        assert_eq!(RegistrationComparison::ChangedSince.to_string(), "changed_since");
        assert_eq!(RegistrationComparison::ComparingSince.to_string(), "comparing_since");
        assert_eq!(RegistrationComparison::ComparedTo.to_string(), "compared_to");
        assert_eq!(RegistrationComparison::LastSubscriptionKey.to_string(), "last_subscription_key");
        assert_eq!(RegistrationComparison::Singleton.to_string(), "singleton");
        assert_eq!(WithdrawnSubscriptionCopies::Table.to_string(), "withdrawn_subscription_copies");
        assert_eq!(WithdrawnSubscriptionCopies::RemoteSubscriptionId.to_string(), "remote_subscription_id");
        assert_eq!(WithdrawnSubscriptionCopies::RegistrationId.to_string(), "registration_id");
        assert_eq!(WithdrawnSubscriptionCopies::Postponements.to_string(), "postponements");
        assert_eq!(WithdrawnSubscriptionCopies::WithdrawalDueAt.to_string(), "withdrawal_due_at");
        assert_eq!(WithdrawnSubscriptionCopies::MayArriveUntil.to_string(), "may_arrive_until");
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
        assert_eq!(SubscriptionPlacementTerms::Table.to_string(), "subscription_placement_terms");
        assert_eq!(SubscriptionPlacementTerms::Singleton.to_string(), "singleton");
        assert_eq!(SubscriptionPlacementTerms::IsSplitByDefault.to_string(), "is_split_by_default");
        assert_eq!(SubscriptionPlacementTerms::Receiver.to_string(), "receiver");
        assert_eq!(SubscriptionPlacementTerms::LastSubscriptionKey.to_string(), "last_subscription_key");
        assert_eq!(SubscriptionPlacementTerms::CopiesOwedTo.to_string(), "copies_owed_to");
        assert_eq!(
            SubscriptionPlacementTerms::CopiesOwedToRegistrationId.to_string(),
            "copies_owed_to_registration_id"
        );
        assert_eq!(SubscriptionPlacementTerms::CompanionsOwedTo.to_string(), "companions_owed_to");
        assert_eq!(SubscriptionPlacementTerms::IsOwedToEveryCopy.to_string(), "is_owed_to_every_copy");
        assert_eq!(ForwardedSubscriptionPlacements::Table.to_string(), "forwarded_subscription_placements");
        assert_eq!(ForwardedSubscriptionPlacements::LocalSubscriptionKey.to_string(), "local_subscription_key");
        assert_eq!(ForwardedSubscriptionPlacements::LeaseUntil.to_string(), "lease_until");
        assert_eq!(ForwardedSubscriptionPlacements::RefusedSince.to_string(), "refused_since");
        assert_eq!(ForwardedSubscriptionPlacements::RegistrationId.to_string(), "registration_id");
        assert_eq!(ForwardedSubscriptionRoutes::Table.to_string(), "forwarded_subscription_routes");
        assert_eq!(ForwardedSubscriptionRoutes::MintedSubscriptionId.to_string(), "minted_subscription_id");
        assert_eq!(ForwardedSubscriptionRoutes::TenantKey.to_string(), "tenant_key");
    }
}
