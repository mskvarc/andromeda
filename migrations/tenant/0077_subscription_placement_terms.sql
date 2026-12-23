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
-- broker adopts the ones it runs under. Another receiver is owed to every
-- companion and every copy, and another default to the copies of the
-- Subscriptions that leave `splitEntities` out.
--
-- `subscription_receiver` holds the receiver alone, which does not say under
-- which default the copies were placed. It is dropped and its successor
-- starts empty, so a tenant's first adoption owes every companion and copy
-- one update, which the tenant's background pass sends a page at a time.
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
-- yet.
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
-- never reached its source is sent only while one is open. The debts recorded
-- until now are not kept: the first adoption owes every copy an update.
-- ============================================================================
drop table subscription_receiver;

drop table forwarded_subscription_redirects;

drop table subscription_companion_redirects;

create table subscription_placement_terms (
    singleton boolean not null default true,
    -- Whether the entities of a Subscription that leaves `splitEntities` out
    -- may be split across context sources.
    is_split_by_default boolean not null,
    -- The receiver every companion and copy notifies, except one that still
    -- owes the update.
    receiver text compression lz4 collate "C" not null,
    constraint pk_subscription_placement_terms primary key (singleton),
    constraint chk_subscription_placement_terms_singleton check (singleton)
);

-- The context sources the request that created the Subscription had passed
-- through. None of them is given a copy, which would return the Subscription
-- to the broker that forwarded it here. The requests that broker updates it
-- with name it as well, so the row is written by the first request that names
-- one. It outlives the companion, which an expiry deletes and a later update
-- creates anew. A Subscription that came through none has no row.
create table subscription_encountered_sources (
    local_subscription_key bigint not null,
    encountered_sources text[] compression lz4 collate "C" not null,
    constraint pk_subscription_encountered_sources primary key (local_subscription_key),
    constraint fk_subscription_encountered_sources_subscription foreign key (local_subscription_key) references subscriptions (subscription_key) on delete cascade
);

-- The sources an existing Subscription came through were not recorded, so a
-- source without a copy may be one of them. Its companion is marked with the
-- instant that is found, and such a source is given no copy until the
-- Subscription or its registration is written after it. NULL for a companion
-- linked from now on.
alter table subscription_companions
    add column origin_unknown_since timestamptz default now();

alter table subscription_companions
    alter column origin_unknown_since drop default;

-- The Subscription members the source may hold, by name. NULL when they are not
-- known, and the source may then hold every member a copy can carry.
alter table forwarded_subscriptions
    add column held_members text[] compression lz4 collate "C";

create table forwarded_subscription_placements (
    local_subscription_key bigint not null,
    -- The instant the lease of the placement ends.
    lease_until timestamptz not null,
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

create table forwarded_subscription_redirects (
    local_subscription_key bigint not null,
    -- Names the change the debt stands for.
    debt_key bigint generated by default as identity not null,
    -- The instant the copy's update is next due. NULL while nothing the
    -- registration advertises brings the copy up to date, until the
    -- Subscription or the registration changes.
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
    -- no deletion, until the registration changes.
    withdrawal_due_at timestamptz,
    -- How often the source failed to delete the copy, up to the longest delay.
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

-- The obligation read and the background pass read what is due, the earliest
-- first.
create index idx_forwarded_subscription_placements_claim on forwarded_subscription_placements (lease_until);

create index idx_subscription_companion_redirects_redirect_due_at on subscription_companion_redirects (redirect_due_at);

create index idx_forwarded_subscription_redirects_redirect_due_at on forwarded_subscription_redirects (redirect_due_at);

create index idx_withdrawn_subscription_copies_withdrawal_due_at on withdrawn_subscription_copies (withdrawal_due_at);

-- Whether a source has yet to delete a copy, and what the removal of a
-- registration asks its source to delete.
create index idx_withdrawn_subscription_copies_registration on withdrawn_subscription_copies (registration_id);
