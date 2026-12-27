-- ============================================================================
-- 0080: Copies at local-only sources
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 5.2.34, 5.5.13, 5.8.1.4, 6.3.18
--
-- A registration that sets `localOnly` calls for a local scope at its context
-- source, which for a Subscription is the `localOnly` of the copy itself. The
-- copies placed until now lack it, and every request for one named the `local`
-- parameter, which is defined for no Subscription resource. A source that
-- refuses the parameter holds no copy, has missed the updates of one it held
-- before and has deleted none. Any other source passes its copy on.
--
-- So each such registration is taken as changed in what its copies are written
-- from. Every copy recorded there owes an update, every open placement and
-- every owed deletion there is due as if none had been tried, and the
-- companions are compared with the registrations written since the first of
-- them, which claims each copy that is missing. A Subscription whose companion
-- holds `origin_unknown_since` is given none there: the source may be one it
-- came through, until the Subscription or the registration is updated.
-- ============================================================================
insert into forwarded_subscription_redirects (
    local_subscription_key,
    redirect_due_at,
    registration_id)
select
    forwarded_subscriptions.local_subscription_key,
    now(),
    forwarded_subscriptions.registration_id
from
    forwarded_subscriptions
    join context_source_registrations on context_source_registrations.id = forwarded_subscriptions.registration_id
where
    context_source_registrations.management_local_only
on conflict (local_subscription_key,
    registration_id)
    do update set
        debt_key = excluded.debt_key,
        redirect_due_at = excluded.redirect_due_at,
        postponements = excluded.postponements;

update
    forwarded_subscription_placements
set
    lease_until = now(),
    refused_since = null,
    postponements = 0
from
    context_source_registrations
where
    context_source_registrations.id = forwarded_subscription_placements.registration_id
    and context_source_registrations.management_local_only;

update
    withdrawn_subscription_copies
set
    withdrawal_due_at = now(),
    postponements = 0
from
    context_source_registrations
where
    context_source_registrations.id = withdrawn_subscription_copies.registration_id
    and context_source_registrations.management_local_only;

update
    registration_comparison
set
    changed_since = least(changed_since, (
            select
                min(modified_at)
            from context_source_registrations
            where
                management_local_only));
