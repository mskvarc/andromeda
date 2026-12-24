-- ============================================================================
-- 0077: Subscription placement terms
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 5.8.1.4, 5.8.2.4, 5.8.5.4, 5.8.6
--
-- A copy placed at a context source follows two settings its Subscription does
-- not state. It notifies the receiver below the origin the broker advertises,
-- and when the Subscription leaves `splitEntities` out, what the deployment
-- defaults it to decides whether the copy carries `q`, `geoQ` and `scopeQ`.
-- The source decides the filters its copy carries, so a copy placed under
-- another default notifies by filters the broker would not leave to it, or by
-- none where the broker expects them to have been applied.
--
-- The settings the broker adopted last are the one row of
-- `subscription_placement_terms`. Before a tenant serves a request, the
-- broker adopts the ones it runs under, which writes that row alone, however
-- many copies there are. Another receiver concerns every companion and every
-- copy, and another default the copies of the Subscriptions that leave
-- `splitEntities` out. The tenant's background pass goes through them in the
-- order of their keys and owes them their update a page at a time, once it has
-- nothing else to send. The row holds how far it has come, so whatever lies
-- beyond is known to be behind.
--
-- `subscription_receiver` holds the receiver alone. It is carried over with
-- the default unknown. A copy placed until now may have missed an update no
-- release recorded, so each owes one whatever the terms. The companions stay
-- as they are, since they hold the receiver and no default. Only where one is
-- still owed the receiver is every one owed it.
--
-- A copy falls behind with its Subscription and its registration as well, and
-- the source goes on deciding by what the copy holds. So the transaction that
-- updates either writes the debt, and the source's acceptance of the update
-- clears it. A debt carries a key that no other debt has, and a later change
-- gives it another one. The update is written from what is read after the key,
-- and clears the debt only while it still carries that key, so a debt outlives
-- every update that was overtaken by the change it stands for.
--
-- The transaction that creates a Subscription owes its companion the same way,
-- so the debt of a companion names the Subscription, which may not have one
-- yet. A Subscription found without a companion, because its creation failed
-- or no origin was advertised then, is owed one from now on.
--
-- An update is a Fragment, which leaves alone what it does not name. A copy's
-- `held_members` are the members its source may hold, so an update names each
-- one the Subscription does not give the copy as deleted, whatever earlier
-- updates the source missed.
--
-- A source that takes no update of its copy is given another one in its place.
-- The placement of that one names it, and the copy it replaces stays recorded,
-- notifying, until the source has accepted the other or notified under it. It
-- then moves to `withdrawn_subscription_copies`, as every copy does that a
-- deletion, an expiry or a registration that stops matching withdraws, and
-- stays there until its source has deleted it or answered that it holds none.
--
-- An attempt that failed is put off, and the `postponements` counted so far say
-- for how long.
--
-- The placements no source has confirmed are carried over, since a copy that
-- never reached its source is sent only while one is open.
--
-- A registration that starts to match calls for copies nothing names yet. The
-- broker is notified of it as the receiver of every companion, and a stop or a
-- failed delivery can lose that notification. So the transaction that creates
-- a registration, or changes what decides on its copies, also says so in the
-- one row of `registration_comparison`. The background pass then compares the
-- companions with the registrations changed since, a page at a time in the
-- order of their local Subscriptions, and claims each copy that is missing. A
-- thousand registrations written meanwhile cost one such walk.
--
-- Codes:
--
--   subscriptions.kind: 1 entity
--   subscriptions.status: 3 expired
-- ============================================================================
create table subscription_placement_terms (
    -- The highest key of a Subscription when the terms were adopted. The
    -- companion and the copies of a later one are placed under them.
    last_subscription_key bigint not null,
    -- The key of the last local Subscription whose companion was owed the
    -- receiver. NULL once every companion was.
    companions_owed_to bigint,
    -- The key of the local Subscription of the last copy that was owed the
    -- terms, the copies being taken in the order of their primary key. NULL
    -- once every copy was.
    copies_owed_to bigint,
    singleton boolean not null default true,
    -- Whether the entities of a Subscription that leaves `splitEntities` out
    -- may be split across context sources. NULL when the terms were adopted by
    -- a release that did not record it.
    is_split_by_default boolean,
    -- Whether the terms are owed to every copy, or to those alone whose
    -- Subscription leaves `splitEntities` out.
    is_owed_to_every_copy boolean not null,
    -- The receiver every companion and copy notifies, except one that still
    -- owes the update.
    receiver text compression lz4 collate "C" not null,
    -- The registration of the last copy that was owed the terms. NULL before
    -- the first one and once every copy was.
    copies_owed_to_registration_id text compression lz4 collate "C",
    constraint pk_subscription_placement_terms primary key (singleton),
    constraint chk_subscription_placement_terms_singleton check (singleton),
    constraint chk_subscription_placement_terms_copies check (copies_owed_to_registration_id is null or copies_owed_to is not null)
);

insert into subscription_placement_terms (
    last_subscription_key,
    companions_owed_to,
    copies_owed_to,
    is_owed_to_every_copy,
    receiver)
select
    coalesce((
        select
            max(subscription_key)
        from subscriptions), 0),
    case when exists (
        select
        from
            subscription_companion_redirects) then
        0
    end,
    0,
    true,
    receiver
from
    subscription_receiver;

drop table subscription_receiver;

drop table forwarded_subscription_redirects;

drop table subscription_companion_redirects;

-- The context sources a Subscription passed through on its way here, as the
-- hops of the `Via` header that names them, in order and without comments. None
-- of them is given a copy, which would return the Subscription to the broker
-- that forwarded it here, and one that had passed through this very tenant is
-- placed nowhere. Every copy is sent with these hops and this broker's own.
--
-- The request that creates the Subscription names them, and so do those the
-- broker that placed it updates it with. One that names every recorded hop and
-- more takes their place. The row outlives the companion, which an expiry
-- deletes and a later update creates anew. A Subscription that came through no
-- source has no row.
create table subscription_encountered_sources (
    local_subscription_key bigint not null,
    encountered_sources text[] compression lz4 collate "C" not null,
    constraint pk_subscription_encountered_sources primary key (local_subscription_key),
    constraint fk_subscription_encountered_sources_subscription foreign key (local_subscription_key) references subscriptions (subscription_key) on delete cascade
);

-- The sources an existing Subscription came through were not recorded, so a
-- source without a copy may be one of them. Its companion is marked with the
-- instant that is found, and such a source is given no copy until the
-- Subscription is written after it or a member of its registration changes that
-- decides on its copies. NULL for a companion linked from now on.
alter table subscription_companions
    add column origin_unknown_since timestamptz default now();

alter table subscription_companions
    alter column origin_unknown_since drop default;

-- A renewal writes a registration as well, and moves its `modified_at`, without
-- changing anything that decides on its copies. So the ones updated in a member
-- that does are named here. A registration created since says so by its
-- `created_at`.
create table reconsidered_registrations (
    registration_id text compression lz4 collate "C" not null,
    constraint pk_reconsidered_registrations primary key (registration_id),
    constraint fk_reconsidered_registrations_registration foreign key (registration_id) references context_source_registrations (id) on delete cascade,
    constraint chk_reconsidered_registrations_registration_id_length check (octet_length(registration_id) <= 1024)
);

-- The Subscription members the source may hold, by name. NULL when they are not
-- known, and the source may then hold every member a copy can carry.
alter table forwarded_subscriptions
    add column held_members text[] compression lz4 collate "C";

create table forwarded_subscription_placements (
    local_subscription_key bigint not null,
    -- The instant the lease of the placement ends.
    lease_until timestamptz not null,
    -- When the source first refused the copy for a reason that can pass, its
    -- credentials or the route to it. NULL while it has not. The placement ends
    -- a day after it.
    refused_since timestamptz,
    -- The debt of the recorded copy that the state its replacement is first
    -- sent in settles. NULL while the recorded copy itself is the one being
    -- placed.
    debt_key bigint,
    -- How often the placement was put off, up to the longest delay.
    postponements smallint not null default 0,
    -- The registration whose context source the copy is placed at.
    registration_id text compression lz4 collate "C" not null,
    -- The identifier the replacement of the recorded copy is sent under. NULL
    -- while the recorded copy itself is the one being placed.
    replacement_subscription_id text compression lz4 collate "C",
    constraint pk_forwarded_subscription_placements primary key (local_subscription_key, registration_id),
    constraint uq_forwarded_subscription_placements_replacement unique (replacement_subscription_id),
    constraint fk_forwarded_subscription_placements_copy foreign key (local_subscription_key, registration_id) references forwarded_subscriptions (local_subscription_key, registration_id) on delete cascade,
    constraint chk_forwarded_subscription_placements_postponements check (postponements between 0 and 16),
    constraint chk_forwarded_subscription_placements_replaces check ((debt_key is null) = (replacement_subscription_id is null)),
    constraint chk_forwarded_subscription_placements_registration_id_length check (octet_length(registration_id) <= 1024),
    constraint chk_forwarded_subscription_placements_replacement_length check (octet_length(replacement_subscription_id) <= 1024)
);

insert into forwarded_subscription_placements (
    local_subscription_key,
    lease_until,
    registration_id)
select
    local_subscription_key,
    lease_until,
    registration_id
from
    forwarded_subscription_claims;

drop table forwarded_subscription_claims;

-- Keyed by the local Subscription, which is owed its companion before it has
-- one.
create table subscription_companion_redirects (
    local_subscription_key bigint not null,
    -- Names the change the debt stands for.
    debt_key bigint generated by default as identity not null,
    -- The instant the companion's update, or its creation, is next due.
    redirect_due_at timestamptz not null,
    -- How often the update was put off, up to the longest delay.
    postponements smallint not null default 0,
    constraint pk_subscription_companion_redirects primary key (local_subscription_key),
    constraint fk_subscription_companion_redirects_subscription foreign key (local_subscription_key) references subscriptions (subscription_key) on delete cascade,
    constraint chk_subscription_companion_redirects_postponements check (postponements between 0 and 16)
);

insert into subscription_companion_redirects (
    local_subscription_key,
    redirect_due_at)
select
    subscription_key,
    now()
from
    subscriptions
where
    kind = 1
    and status <> 3
    and local_only is not true
    and not exists (
        select
        from
            subscription_companions
        where
            subscription_companions.local_subscription_key = subscriptions.subscription_key);

create table forwarded_subscription_redirects (
    local_subscription_key bigint not null,
    -- Names the change the debt stands for.
    debt_key bigint generated by default as identity not null,
    -- The instant the copy's update is next due. NULL while nothing the
    -- registration advertises brings the copy up to date, until the
    -- Subscription or a member of the registration the copy depends on
    -- changes.
    redirect_due_at timestamptz,
    -- How often the update was put off, up to the longest delay.
    postponements smallint not null default 0,
    -- The registration whose context source holds the copy.
    registration_id text compression lz4 collate "C" not null,
    constraint pk_forwarded_subscription_redirects primary key (local_subscription_key, registration_id),
    constraint fk_forwarded_subscription_redirects_copy foreign key (local_subscription_key, registration_id) references forwarded_subscriptions (local_subscription_key, registration_id) on delete cascade,
    constraint chk_forwarded_subscription_redirects_postponements check (postponements between 0 and 16),
    constraint chk_forwarded_subscription_redirects_registration_id_length check (octet_length(registration_id) <= 1024)
);

-- A row outlives the Subscription and the registration it came from, so it
-- references neither. The registration, read when the deletion is sent, names
-- the source.
create table withdrawn_subscription_copies (
    -- The instant the copy's deletion is next due. NULL while its source takes
    -- no deletion, until a member of the registration changes that says what
    -- its source holds or how it is reached.
    withdrawal_due_at timestamptz,
    -- Until when what was sent under the copy's claim may reach the source, so
    -- its answer that it holds none ends nothing before. The end of the lease
    -- when the copy was withdrawn, and a minute after that at most for a claim
    -- that was put off, whose lease ends at the next attempt. A send that ends
    -- without an answer after that moves it a lease ahead. NULL when no claim
    -- was open.
    may_arrive_until timestamptz,
    -- How often the source failed to delete the copy, up to the longest delay.
    -- A deletion that only waited is not counted.
    postponements smallint not null default 0,
    -- The identifier the copy carries at the context source.
    remote_subscription_id text compression lz4 collate "C" not null,
    -- The registration whose context source holds the copy.
    registration_id text compression lz4 collate "C" not null,
    constraint pk_withdrawn_subscription_copies primary key (remote_subscription_id),
    constraint chk_withdrawn_subscription_copies_postponements check (postponements between 0 and 16),
    constraint chk_withdrawn_subscription_copies_remote_length check (octet_length(remote_subscription_id) <= 1024),
    constraint chk_withdrawn_subscription_copies_registration_id_length check (octet_length(registration_id) <= 1024)
);

create table registration_comparison (
    -- The `modifiedAt` of the first registration written since the last walk
    -- began that may call for a copy. NULL while there is none.
    changed_since timestamptz,
    -- The same instant for the walk under way. NULL while there is none.
    comparing_since timestamptz,
    -- The key of the last local Subscription whose companion the walk under way
    -- has compared.
    compared_to bigint,
    -- The highest key of a Subscription when that walk began. A later one is
    -- compared with every registration when it is given its companion.
    last_subscription_key bigint,
    singleton boolean not null default true,
    constraint pk_registration_comparison primary key (singleton),
    constraint chk_registration_comparison_singleton check (singleton),
    constraint chk_registration_comparison_walk check ((comparing_since is null) = (compared_to is null) and (comparing_since is null) = (last_subscription_key is null))
);

insert into registration_comparison default values;

-- The obligation read reads the earliest instant of each table, and the pass
-- the companions due, the earliest first.
create index idx_forwarded_subscription_placements_claim on forwarded_subscription_placements (lease_until);

create index idx_subscription_companion_redirects_redirect_due_at on subscription_companion_redirects (redirect_due_at);

create index idx_forwarded_subscription_redirects_redirect_due_at on forwarded_subscription_redirects (redirect_due_at);

create index idx_withdrawn_subscription_copies_withdrawal_due_at on withdrawn_subscription_copies (withdrawal_due_at);

-- The background pass goes from one registration with something due to the
-- next and reads what is due there. The last index also says whether a source
-- has yet to delete a copy, and what the removal of a registration asks its
-- source to delete.
create index idx_forwarded_subscription_placements_registration_claim on forwarded_subscription_placements (registration_id, lease_until);

create index idx_forwarded_subscription_redirects_registration_due on forwarded_subscription_redirects (registration_id, redirect_due_at);

create index idx_withdrawn_subscription_copies_registration_due on withdrawn_subscription_copies (registration_id, withdrawal_due_at);
