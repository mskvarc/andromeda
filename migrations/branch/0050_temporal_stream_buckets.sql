-- ============================================================================
-- 0050: Temporal stream buckets
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.10, 4.11 and 5.7.4.4
--
-- A temporal geo-query (clause 5.7.4.4 step S3) keeps an Entity one of whose
-- instances of the GeoProperty inside the window meets the relation. A
-- stream's extent holds every geometry the stream ever recorded and knows no
-- time, so a moving geometry stays a candidate for every place it has been,
-- whatever the window.
--
-- A row here summarises one stream over one bucket of `observedAt`, a
-- fifteen-minute step on the grid from the Unix epoch. It holds the 2D box of
-- the geometries the stream recorded in the bucket, each read by its
-- great-circle reach where it has one. While those geometries share one box
-- the bucket keeps it exactly, so the bucket of a static geometry meets only
-- a box that reaches the geometry, not every box that reaches its grid cell.
-- Geometries with different boxes grow the bucket by their box widened
-- outwards to a grid of 0.01 degree, so a geometry moving within the cells
-- its bucket has widened over rewrites no row. The fill keeps a bucket's box
-- exact when the least and the greatest of each side agree across its rows,
-- else widens it. A geometry keeps its altitude and a reach has none, and
-- `st_collect` refuses to gather the two together, so each is collected
-- flattened. A geo-query whose window is on `observedAt` reads its candidates
-- through the index by attribute, box and bucket, and probes a candidate's
-- history only in its buckets whose box meets the relation's. A row without
-- `observedAt` belongs to no bucket, since clause 4.11 makes it match no
-- window on `observedAt`. Nor does an empty geometry (RFC 7946 section 3.1),
-- which has no box and meets no relation that admits one. A box only grows,
-- so after an instance deletion or modification it still holds every
-- geometry of its bucket the stream holds.
--
-- Retention deletes a bucket once its `recorded_through` lies at or before
-- the start of the oldest history chunk it keeps, because every row that grew
-- the bucket was recorded before that chunk and left with its own.
--
-- The table is filled from the branch's own history inside the migrator's
-- transaction, before the broker serves the schema, since a missing bucket
-- would hide its stream from every geo-query. Filling it and building its
-- index take about 1.2 to 1.5 s per million history rows the rowstore holds,
-- and about 2 s per million the columnstore holds. A Snapshot created later
-- fills it from empty relations, and a clone copies the buckets beside the
-- history they summarise.
--
-- A row is inserted per stream and bucket and rewritten while its box grows
-- or its write clock steps on. A rewrite that only steps the write clock is
-- heap-only when its page has room. One that grows the box changes an
-- indexed column, so it is not heap-only and adds a primary-key and a GiST
-- entry. Nearly every rewrite of a live feed grows the box, so the table
-- keeps the default fillfactor, and room reserved on a page would go to those
-- rewrites rather than buy a heap-only one. The table grows
-- without bound while retention is off, and an autovacuum scans the whole box
-- index even when it removes nothing from it, so the triggers are
-- proportional like the history tables'. Vacuum runs after 200 changed rows
-- plus 5 % of the table, or 1000 inserted rows plus 5 %, and analyse after
-- 200 rows plus 5 %. The runs thin out as the index grows, and the tail of
-- the table is never truncated.
-- ============================================================================
create table temporal_stream_buckets (
    -- The stream the bucket summarises.
    stream_key bigint not null,
    -- The first instant of the bucket.
    bucket_start timestamptz not null,
    -- The end of the fifteen-minute step of the write clock holding the latest
    -- `recorded_at` among the rows that grew the bucket.
    recorded_through timestamptz not null,
    -- The stream's attribute, which leads the box index.
    attribute_name_key integer not null,
    -- The 2D box of the geometries the stream recorded in the bucket, exact
    -- or widened to the grid.
    value_extent geometry compression lz4 not null,
    constraint pk_temporal_stream_buckets primary key (stream_key, bucket_start),
    -- Every path that removes a stream (the deletion of its Evolution or its
    -- attribute, retention's garbage collection) removes its buckets.
    constraint fk_temporal_stream_buckets_stream foreign key (stream_key) references temporal_attribute_streams (stream_key) on delete cascade
)
with (
    vacuum_truncate = false,
    autovacuum_vacuum_insert_scale_factor = 0.05,
    autovacuum_vacuum_insert_threshold = 1000,
    autovacuum_vacuum_scale_factor = 0.05,
    autovacuum_vacuum_threshold = 200,
    autovacuum_analyze_scale_factor = 0.05,
    autovacuum_analyze_threshold = 200
);

insert into temporal_stream_buckets (
    stream_key,
    bucket_start,
    recorded_through,
    attribute_name_key,
    value_extent)
select
    grown.stream_key,
    grown.bucket_start,
    date_bin(interval '15 minutes', grown.recorded_at, 'epoch'::timestamptz) + (interval '15 minutes'),
    grown.attribute_name_key,
    (
        case when (grown.one_box) then
            grown.extent
        else
            st_makeenvelope(least(st_xmin(grown.extent), floor(st_xmin(grown.extent) / (0.01)) * (0.01)), least(st_ymin(grown.extent), floor(st_ymin(grown.extent) / (0.01)) * (0.01)), greatest(st_xmax(grown.extent), ceil(st_xmax(grown.extent) / (0.01)) * (0.01)), greatest(st_ymax(grown.extent), ceil(st_ymax(grown.extent) / (0.01)) * (0.01)), 4326)
        end)
from (
    select
        h.stream_key,
        date_bin(interval '15 minutes', h.observed_at, 'epoch'::timestamptz) as bucket_start,
        s.attribute_name_key,
        st_envelope(st_collect(st_force2d(coalesce(h.value_geometry_reach, h.value_geometry)))) as extent,
        min(st_xmin(coalesce(h.value_geometry_reach, h.value_geometry))) = max(st_xmin(coalesce(h.value_geometry_reach, h.value_geometry)))
        and min(st_ymin(coalesce(h.value_geometry_reach, h.value_geometry))) = max(st_ymin(coalesce(h.value_geometry_reach, h.value_geometry)))
        and min(st_xmax(coalesce(h.value_geometry_reach, h.value_geometry))) = max(st_xmax(coalesce(h.value_geometry_reach, h.value_geometry)))
        and min(st_ymax(coalesce(h.value_geometry_reach, h.value_geometry))) = max(st_ymax(coalesce(h.value_geometry_reach, h.value_geometry))) as one_box,
        max(h.recorded_at) as recorded_at
    from
        attribute_history as h
        join temporal_attribute_streams as s on s.stream_key = h.stream_key
    where
        h.value_geometry is not null
        and not st_isempty(h.value_geometry)
        and h.observed_at is not null
    group by
        h.stream_key,
        date_bin(interval '15 minutes', h.observed_at, 'epoch'::timestamptz),
        s.attribute_name_key) as grown;

-- A temporal geo-query's candidates, the buckets of one GeoProperty whose box
-- meets the relation's and whose start lies in the window, read through the
-- box and the bucket together.
create index idx_temporal_stream_buckets_value_extent on temporal_stream_buckets using gist (attribute_name_key, value_extent, bucket_start);
