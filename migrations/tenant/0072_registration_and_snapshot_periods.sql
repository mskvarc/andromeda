-- ============================================================================
-- 0072: Registration and Snapshot periods
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.5.19.1 and 4.6.4, Tables 5.2.9-1,
-- 5.2.34-1 and 5.2.41-1
--
-- A registration's `management.cooldown` and `management.timeout` are each a
-- Number greater than 0, a period in milliseconds that may carry a fraction.
-- `management_cooldown_milliseconds` and `management_timeout_milliseconds`
-- hold each as the exact decimal written, in place of the two integer
-- columns, whose whole numbers the rows written so far carry across
-- unchanged.
--
-- A registration's `refreshRate` and `management.cacheDuration` and a
-- Snapshot's `snapshotLifetime` are ISO 8601 durations, held as whole months,
-- whole days and whole microseconds. `refresh_rate_interval`,
-- `management_cache_duration_interval` and `snapshot_lifetime_interval` hold
-- each as an `interval`, in place of the three text columns.
--
-- A stored text is read with the carry the broker reads a duration with,
-- applied to every element, as a stored text can carry a fraction on several
-- of them. The months are 12 times the years plus the months. The days are
-- the days plus 30 for each month of the months' fraction. The microseconds
-- are those of the hours, minutes and seconds plus 86,400,000,000 for each day
-- of the days' fraction. `numeric` holds each total exactly, and the interval
-- is built from its three fields. A part finer than a microsecond is rounded
-- to the nearest microsecond, a half away from zero. A text past 2,147,483,647
-- months, 2,147,483,647 days or 9,223,372,036,854,775,807 microseconds, or at
-- all three bounds at once, is removed, as is a text of another shape.
--
-- A check holds each millisecond column to a finite number greater than 0:
-- the upper bound `'Infinity'` lies above every finite number and below
-- `'NaN'`, so it refuses both. The check that a registration declaring no
-- `management` stores none of its members names the new columns. The checks
-- are added `not valid`, so they test the rows written from now on, and are
-- validated on their own later.
-- ============================================================================
-- The interval the stored ISO 8601 duration `stored` is held as, as one row;
-- NULL past a bound, and no row for a text of another shape. A set-returning
-- function whose body is one query is inlined into the statement that reads it,
-- so a table converts in one plan; a scalar function with a query for its body
-- would run that query anew for every row.
create function pg_temp.held_interval (stored text)
    returns table (
        held interval)
    language sql
    stable
    parallel safe
    begin atomic
        select
            case when held.months > 2147483647
                or held.days > 2147483647
                or held.microseconds > 9223372036854775807
                or (held.months = 2147483647
                    and held.days = 2147483647
                    and held.microseconds = 9223372036854775807) then
                null
            else
                format('%s months %s days %s microseconds', held.months, held.days, held.microseconds)::interval
            end
        from
            regexp_match(stored, '^P(?:([0-9]+(?:\.[0-9]+)?)Y)?(?:([0-9]+(?:\.[0-9]+)?)M)?(?:([0-9]+(?:\.[0-9]+)?)D)?(?:T(?:([0-9]+(?:\.[0-9]+)?)H)?(?:([0-9]+(?:\.[0-9]+)?)M)?(?:([0-9]+(?:\.[0-9]+)?)S)?)?$') as matched (elements)
            cross join lateral (
                select
                    coalesce(matched.elements[1]::numeric, 0) * 12 + coalesce(matched.elements[2]::numeric, 0) as months,
                    coalesce(matched.elements[3]::numeric, 0) as days,
                    coalesce(matched.elements[4]::numeric, 0) * 3600000000 + coalesce(matched.elements[5]::numeric, 0) * 60000000 + coalesce(matched.elements[6]::numeric, 0) * 1000000 as time) as totals
            cross join lateral (
                select
                    totals.days + (totals.months - trunc(totals.months)) * 30 as days) as carried
            cross join lateral (
                select
                    trunc(totals.months) as months,
                    trunc(carried.days) as days,
                    round((carried.days - trunc(carried.days)) * 86400000000 + totals.time) as microseconds) as held
        where
            matched.elements is not null;
    end;

alter table context_source_registrations
    add column management_cooldown_milliseconds numeric compression lz4,
    add column management_timeout_milliseconds numeric compression lz4,
    add column refresh_rate_interval interval,
    add column management_cache_duration_interval interval;

update
    context_source_registrations
set
    management_cooldown_milliseconds = management_cooldown,
    management_timeout_milliseconds = management_timeout,
    refresh_rate_interval = (
        select
            converted.held
        from
            pg_temp.held_interval(refresh_rate) as converted),
    management_cache_duration_interval = (
        select
            converted.held
        from
            pg_temp.held_interval(management_cache_duration) as converted)
where
    num_nonnulls(management_cooldown, management_timeout, refresh_rate, management_cache_duration) > 0;

alter table context_source_registrations
    drop column management_cooldown,
    drop column management_timeout,
    drop column refresh_rate,
    drop column management_cache_duration;

alter table context_source_registrations
    add constraint chk_csr_management_presence check (is_management_declared or num_nonnulls(management_cache_duration_interval, management_cooldown_milliseconds, management_local_only, management_timeout_milliseconds) = 0) not valid,
    add constraint chk_csr_management_cooldown_milliseconds_positive check (management_cooldown_milliseconds > 0 and management_cooldown_milliseconds < 'Infinity') not valid,
    add constraint chk_csr_management_timeout_milliseconds_positive check (management_timeout_milliseconds > 0 and management_timeout_milliseconds < 'Infinity') not valid;

alter table snapshots
    add column snapshot_lifetime_interval interval;

update
    snapshots
set
    snapshot_lifetime_interval = (
        select
            converted.held
        from
            pg_temp.held_interval(snapshot_lifetime) as converted)
where
    snapshot_lifetime is not null;

alter table snapshots
    drop column snapshot_lifetime;

drop function pg_temp.held_interval;
