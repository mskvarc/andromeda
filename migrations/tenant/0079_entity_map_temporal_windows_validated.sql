-- ============================================================================
-- 0079: Entity map temporal windows validated
-- ============================================================================
-- The checks that hold `window_digest` to the 32 bytes of a digest beside a
-- recorded request validate here, in a transaction of their own. The
-- validation reads `entity_maps` under `share update exclusive`.
-- ============================================================================
alter table entity_maps validate constraint chk_entity_maps_window_digest_length;

alter table entity_maps validate constraint chk_entity_maps_window_record;
