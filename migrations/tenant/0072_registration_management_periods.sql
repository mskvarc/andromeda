-- ============================================================================
-- 0072: Registration management periods
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clause 4.6.4, Table 5.2.34-1
--
-- A registration's `management.cooldown` and `management.timeout` are each a
-- Number greater than 0, a period in milliseconds that may carry a fraction.
-- `management_cooldown_milliseconds` and `management_timeout_milliseconds`
-- hold each as the exact decimal written, in place of the two integer
-- columns, whose whole numbers the rows written so far carry across
-- unchanged.
--
-- A check holds each new column to a finite number greater than 0: the
-- upper bound `'Infinity'` lies above every finite number and below
-- `'NaN'`, so it refuses both. The check that a registration declaring no
-- `management` stores none of its members names the new columns. The checks
-- are added `not valid`, so they test the rows written from now on, and are
-- validated on their own later.
-- ============================================================================
alter table context_source_registrations
    add column management_cooldown_milliseconds numeric compression lz4,
    add column management_timeout_milliseconds numeric compression lz4;

update
    context_source_registrations
set
    management_cooldown_milliseconds = management_cooldown,
    management_timeout_milliseconds = management_timeout
where
    num_nonnulls(management_cooldown, management_timeout) > 0;

alter table context_source_registrations
    drop column management_cooldown,
    drop column management_timeout;

alter table context_source_registrations
    add constraint chk_csr_management_presence check (is_management_declared or num_nonnulls(management_cache_duration, management_cooldown_milliseconds, management_local_only, management_timeout_milliseconds) = 0) not valid,
    add constraint chk_csr_management_cooldown_milliseconds_positive check (management_cooldown_milliseconds > 0 and management_cooldown_milliseconds < 'Infinity') not valid,
    add constraint chk_csr_management_timeout_milliseconds_positive check (management_timeout_milliseconds > 0 and management_timeout_milliseconds < 'Infinity') not valid;
