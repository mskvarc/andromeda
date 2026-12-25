-- ============================================================================
-- 0078: Entity map temporal windows
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.3.6.7 and 5.5.14
--
-- A temporal request under an Entity Map may read another window than the
-- request that created the map. An entity without an instance in that window
-- is left out of the page and still matches the request the map stands for, so
-- it stays in the map. Each map therefore records which window it was created
-- for, and a request over that window alone takes entities out of it.
--
-- A map stored until now records none, and so loses no entity to a temporal
-- request until it expires. The column starts out NULL for each of them, so
-- adding it rewrites no row. Its checks are added `not valid`, so they test the
-- maps written from now on, and are validated on their own later.
-- ============================================================================
alter table entity_maps
-- The SHA-256 digest of the temporal query of the creating request, its
-- time property and the interval it reads on it. NULL for a map a request
-- without a temporal query created, and for one stored before the window
-- was recorded.
    add column window_digest bytea compression lz4,
    add constraint chk_entity_maps_window_digest_length check (octet_length(window_digest) = 32) not valid,
    add constraint chk_entity_maps_window_record check (window_digest is null or request_kind is not null) not valid;
