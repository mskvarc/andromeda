-- ============================================================================
-- 0069: Encoded geometry conversion
-- ============================================================================
-- Spec: ETSI GS CIM 009 v1.9.1 clauses 4.7.2 and 4.10
--
-- A GeoProperty value written as a JSON string that encodes a GeoJSON
-- geometry is that geometry. A row or an element holding such a string as
-- text under the string kind is rewritten to hold the geometry under the
-- geometry kind, as a write of the same geometry written as an object holds
-- it. The `bbox` of the string is kept, and its `id` when it is a string
-- other than the NGSI-LD Null. No other foreign member is kept, as the
-- history of such a value holds none. The queues of the tenant are converted
-- here, the branch set then converts every branch, the live one and each
-- Snapshot's, and the tenant set then drops the functions. Only a row that
-- holds such a string is rewritten. No modification time changes, and no
-- history row or notification is added.
--
-- Codes:
--
--   sub_attribute.attribute_kind: 3 GeoProperty
--   sub_attribute.value_kind: 2 string, 4 geometry
--   attribute_instance_record.attribute_kind: 3 GeoProperty
--   attribute_instance_record.value_kind: 2 string, 4 geometry
--
-- The functions of schema `encoded_geometry_conversion` serve this
-- conversion and the branch set's, and nothing else calls one. Every release
-- admitted a string only when it was one JSON value whose positions all
-- carry an altitude or none does and whose `bbox` IETF RFC 7946 section 5
-- admits, but passed over its foreign members, `id` included, unread. Such a
-- member can hold an escape of a NUL character or of an unpaired surrogate,
-- which the JSON functions of the server refuse wherever the text holds it,
-- and can nest deeper than those functions read. The functions read the text
-- with every such escape set aside and, in a text that can nest that deep,
-- every container nested deeper than a position written as `null`. The two
-- functions that convert the queue composites serve this file alone, so they
-- live in `pg_temp` and the file drops them at its end.
--
-- A `bbox` number is written as the double it reads as, in the shortest
-- spelling that reads back as that double, as a write spells it. The server
-- spells a double so only while `extra_float_digits` is above zero, which
-- this file and the branch set's set for their own transactions.
-- ============================================================================
set local extra_float_digits = 1;

-- The functions the conversion of this set and of the branch set share.
create schema encoded_geometry_conversion;

-- The point of the unit sphere a longitude and a latitude in degrees name, as
-- a vector of three-dimensional space.
create function encoded_geometry_conversion.unit_vector (longitude float8, latitude float8)
    returns float8[]
    language sql
    immutable
    parallel safe
    return array[cos(radians(latitude)) * cos(radians(longitude)), cos(radians(latitude)) * sin(radians(longitude)), sin(radians(latitude))];

-- The cross product of two vectors, normal to the plane they span.
create function encoded_geometry_conversion.cross_product (a float8[], b float8[])
    returns float8[]
    language sql
    immutable
    parallel safe
    return array[a[2] * b[3] - a[3] * b[2], a[3] * b[1] - a[1] * b[3], a[1] * b[2] - a[2] * b[1]];

-- The dot product of two vectors.
create function encoded_geometry_conversion.dot_product (a float8[], b float8[])
    returns float8
    language sql
    immutable
    parallel safe
    return a[1] * b[1] + a[2] * b[2] + a[3] * b[3];

-- `vector` scaled to length 1, NULL when it is shorter than the double
-- epsilon and so names no direction.
create function encoded_geometry_conversion.normalized (vector float8[])
    returns float8[]
    language sql
    immutable
    parallel safe
    return (
        select
            case when measured.magnitude >= 2.220446049250313e-16 then
                array[vector[1] * (1 / measured.magnitude), vector[2] * (1 / measured.magnitude), vector[3] * (1 / measured.magnitude)]
            end
        from (
            select
                sqrt(encoded_geometry_conversion.dot_product(vector, vector)) as magnitude) as measured);

-- The lowest and the highest latitude, in degrees, of the minor great-circle
-- arc from (x1, y1) to (x2, y2). The arc lies on the great circle normal to
-- the cross product of its ends. The circle's northernmost point is the
-- north pole less its component along that normal, and the arc passes it
-- exactly when it lies between the ends in the arc's own sense of rotation;
-- the southernmost point is its antipode. Ends that coincide or are
-- antipodal name no circle, and the equator, every point of which is
-- northernmost, names no such point. A latitude within 1e-5 degrees of a
-- pole is taken as the pole, as the arcsine loses its precision there.
create function encoded_geometry_conversion.arc_latitudes (x1 float8, y1 float8, x2 float8, y2 float8)
    returns float8[]
    language sql
    immutable
    parallel safe
    return (
        select
            array[least(y1, y2, case when crest.south_on_arc then 0 - crest.latitude end), greatest(y1, y2, case when crest.north_on_arc then crest.latitude end)]
        from (
            select
                encoded_geometry_conversion.unit_vector(x1, y1) as a,
                encoded_geometry_conversion.unit_vector(x2, y2) as b) as ends
            cross join lateral (
                select
                    encoded_geometry_conversion.cross_product(ends.a, ends.b) as normal) as circle
            cross join lateral (
                select
                    encoded_geometry_conversion.dot_product(circle.normal, circle.normal) as spread) as span
            cross join lateral (
                select
                    case when span.spread >= 2.220446049250313e-16 then
                        encoded_geometry_conversion.normalized(array[0 - circle.normal[1] * (circle.normal[3] / span.spread), 0 - circle.normal[2] * (circle.normal[3] / span.spread), 1 - circle.normal[3] * (circle.normal[3] / span.spread)])
                    end as northmost) as extreme
            cross join lateral (
                select
                    array[0 - extreme.northmost[1], 0 - extreme.northmost[2], 0 - extreme.northmost[3]] as southmost,
                    degrees(asin(least(greatest(extreme.northmost[3], -1), 1))) as latitude) as peak
            cross join lateral (
                select
                    encoded_geometry_conversion.dot_product(encoded_geometry_conversion.cross_product(ends.a, extreme.northmost), circle.normal) >= 0
                    and encoded_geometry_conversion.dot_product(encoded_geometry_conversion.cross_product(extreme.northmost, ends.b), circle.normal) >= 0 as north_on_arc,
                    encoded_geometry_conversion.dot_product(encoded_geometry_conversion.cross_product(ends.a, peak.southmost), circle.normal) >= 0
                    and encoded_geometry_conversion.dot_product(encoded_geometry_conversion.cross_product(peak.southmost, ends.b), circle.normal) >= 0 as south_on_arc,
                    case when peak.latitude > 89.99999 then
                        90
                    else
                        peak.latitude
                    end as latitude) as crest);

-- Where the position (x, y) lies against the closed ring (xs, ys): 0 within
-- a relative 1e-9 of one of its edges, taken as on its boundary, otherwise 1
-- inside it by a nonzero winding number and -1 outside. An edge winds upward
-- when it holds the ordinate y at its start but not at its end and turns left
-- of the position, and downward when it holds it at its end and turns right,
-- so a vertex level with the position is counted once.
create function encoded_geometry_conversion.ring_position (xs float8[], ys float8[], x float8, y float8)
    returns integer
    language sql
    immutable
    parallel safe
    return (
        select
            case when coalesce(bool_or(edge.near), false) then
                0
            when coalesce(sum(edge.winding), 0) <> 0 then
                1
            else
                -1
            end
        from
            generate_series(1, cardinality(xs) - 1) as step (start)
            cross join lateral (
                select
                    xs[step.start] as x1,
                    ys[step.start] as y1,
                    xs[step.start + 1] as x2,
                    ys[step.start + 1] as y2) as ends
            cross join lateral (
                select
                    (ends.x1 - x) * (ends.y2 - y) - (ends.y1 - y) * (ends.x2 - x) as turn,
                    (ends.x2 - ends.x1) * (ends.x2 - ends.x1) + (ends.y2 - ends.y1) * (ends.y2 - ends.y1) as span) as segment
            cross join lateral (
                select
                    case when segment.span > 0 then
                        greatest(0, least(1, ((x - ends.x1) * (ends.x2 - ends.x1) + (y - ends.y1) * (ends.y2 - ends.y1)) / segment.span))
                    else
                        0
                    end as share) as foot
            cross join lateral (
                select
                    sqrt((x - ends.x1 - foot.share * (ends.x2 - ends.x1)) * (x - ends.x1 - foot.share * (ends.x2 - ends.x1)) + (y - ends.y1 - foot.share * (ends.y2 - ends.y1)) * (y - ends.y1 - foot.share * (ends.y2 - ends.y1))) <= 1e-9 * greatest(1, abs(x), abs(y), abs(ends.x1), abs(ends.y1), abs(ends.x2), abs(ends.y2)) as near,
                    case when ends.y1 <= y then
                        case when ends.y2 >= y
                            and ends.y2 <> y
                            and segment.turn > 0 then
                            1
                        else
                            0
                        end
                    when ends.y2 <= y
                        and segment.turn < 0 then
                        -1
                    else
                        0
                    end as winding) as edge);

-- Whether the polygon `part` holds the pole at `pole_latitude`, 90 or -90,
-- read as `near` reads it: every edge a great-circle arc, and the inside the
-- region its rings enclose within the hemisphere centred on the middle of the
-- box its positions span in three-dimensional space. The gnomonic projection
-- centred there maps every great circle to a straight line, so the pole lies
-- in the polygon exactly when its projection lies in the projected rings. A
-- polygon whose positions do not all lie inside that hemisphere by more than
-- 1e-6, as the cosine of their angle from the centre, is read with straight
-- edges in longitude and latitude. A position lies in the rings when it is
-- on the exterior ring, or inside it and not inside the first hole whose
-- ring or inside holds it. A polygon within 1e-12 of either side of the
-- hemisphere test is read both ways, and a pole near a ring is on it, so
-- rounding can add a pole the polygon does not hold but never leave out one
-- it holds.
create function encoded_geometry_conversion.polygon_holds_pole (part geometry, pole_latitude float8)
    returns boolean
    language sql
    immutable
    parallel safe
    return (
        with positions as (
            select
                dumped.path[1] as ring,
                dumped.path[2] as position,
                st_x(dumped.geom) as longitude,
                st_y(dumped.geom) as latitude,
                encoded_geometry_conversion.unit_vector(st_x(dumped.geom), st_y(dumped.geom)) as point
            from
                st_dumppoints(part) as dumped
),
frame as (
    select
        centred.centre,
        axis.east,
        encoded_geometry_conversion.cross_product(centred.centre, axis.east) as north,
        (
            select
                min(encoded_geometry_conversion.dot_product(centred.centre, positions.point))
            from
                positions) as lowest,
        encoded_geometry_conversion.dot_product(centred.centre, encoded_geometry_conversion.unit_vector(0, pole_latitude)) as pole_height
    from (
        select
            encoded_geometry_conversion.normalized(array[(min(point[1]) + max(point[1])) / 2, (min(point[2]) + max(point[2])) / 2, (min(point[3]) + max(point[3])) / 2]) as centre
        from
            positions) as centred
        cross join lateral (
            select
                coalesce(encoded_geometry_conversion.normalized(encoded_geometry_conversion.cross_product(array[0, 0, 1]::float8[], centred.centre)), array[0, 1, 0]::float8[]) as east) as axis
    where
        centred.centre is not null
),
readings as (
    select
        false as projected,
        positions.ring,
        array_agg(positions.longitude order by positions.position) as xs,
        array_agg(positions.latitude order by positions.position) as ys,
        0::float8 as x,
        pole_latitude as y
    from
        positions
    where
        not exists (
            select
            from
                frame
            where
                frame.lowest > 1e-6 + 1e-12)
    group by
        positions.ring
    union all
    select
        true,
        positions.ring,
        array_agg(encoded_geometry_conversion.dot_product(frame.east, positions.point) / encoded_geometry_conversion.dot_product(frame.centre, positions.point) order by positions.position),
        array_agg(encoded_geometry_conversion.dot_product(frame.north, positions.point) / encoded_geometry_conversion.dot_product(frame.centre, positions.point) order by positions.position),
        min(encoded_geometry_conversion.dot_product(frame.east, encoded_geometry_conversion.unit_vector(0, pole_latitude)) / frame.pole_height),
        min(encoded_geometry_conversion.dot_product(frame.north, encoded_geometry_conversion.unit_vector(0, pole_latitude)) / frame.pole_height)
    from
        frame
        cross join positions
    where
        frame.lowest > 1e-6 - 1e-12
        and frame.pole_height > 1e-6 - 1e-12
    group by
        positions.ring
),
placed as (
    select
        readings.projected,
        readings.ring,
        encoded_geometry_conversion.ring_position(readings.xs, readings.ys, readings.x, readings.y) as place
    from
        readings
)
select
    coalesce(bool_or(exterior.place = 0
            or (exterior.place = 1
                and not exists (
                    select
                    from
                        placed as hole
                    where
                        hole.projected = exterior.projected
                        and hole.ring > 1
                        and hole.place = 1
                        and not exists (
                            select
                            from
                                placed as earlier
                            where
                                earlier.projected = hole.projected
                                and earlier.ring > 1
                                and earlier.ring < hole.ring
                                and earlier.place = 0)))), false)
from
    placed as exterior
where
    exterior.ring = 1);

-- The rectangle the geometry `written` covers when its edges are read as the
-- great-circle arcs `near` measures along. Each arc spans the latitudes
-- between its ends. An arc whose ends lie more than 180 degrees of longitude
-- apart runs across the antimeridian, so the rectangle takes every
-- longitude, and as `ST_MakeValid` can node such an edge at a vertex the arcs
-- to which bow to a pole, it reaches the pole of each hemisphere the arc's
-- ends lie in. A polygon that holds a pole reaches it at every longitude.
-- The rectangle is kept where it extends past the planar box by more than
-- 5e-7 degrees on some side, and is NULL otherwise, as for every point; a
-- kept one is widened by 1e-6 degrees on every side, within the axes. A
-- write keeps a reach only past 1e-6 degrees, so between the two bounds a
-- reach is kept where a write leaves it out, a wider index box, and rounding
-- never leaves out or narrows a reach a write keeps.
create function encoded_geometry_conversion.reach_of (written geometry)
    returns geometry
    language sql
    immutable
    parallel safe
    return (
        with arcs as (
            select
                st_x(st_startpoint(segment.geom)) as x1,
                st_y(st_startpoint(segment.geom)) as y1,
                st_x(st_endpoint(segment.geom)) as x2,
                st_y(st_endpoint(segment.geom)) as y2
            from
                st_dumpsegments(written) as segment
),
bounds as (
    select
        min(least(arcs.x1, arcs.x2)) as planar_west,
        max(greatest(arcs.x1, arcs.x2)) as planar_east,
        min(least(arcs.y1, arcs.y2)) as planar_south,
        max(greatest(arcs.y1, arcs.y2)) as planar_north,
        min(arc.latitudes[1]) as arc_south,
        max(arc.latitudes[2]) as arc_north,
        coalesce(bool_or(abs(arcs.x2 - arcs.x1) > 180), false) as crosses,
        coalesce(bool_or(abs(arcs.x2 - arcs.x1) > 180
                and least(arcs.y1, arcs.y2) < 0), false) as repaired_south,
        coalesce(bool_or(abs(arcs.x2 - arcs.x1) > 180
                and greatest(arcs.y1, arcs.y2) > 0), false) as repaired_north
    from
        arcs
        cross join lateral (
            select
                encoded_geometry_conversion.arc_latitudes(arcs.x1, arcs.y1, arcs.x2, arcs.y2) as latitudes) as arc
),
poles as (
    select
        coalesce(bool_or(encoded_geometry_conversion.polygon_holds_pole(part.geom, -90)), false) as south,
        coalesce(bool_or(encoded_geometry_conversion.polygon_holds_pole(part.geom, 90)), false) as north
    from
        st_dump(written) as part
    where
        st_geometrytype(part.geom) = 'ST_Polygon'
),
reach as (
    select
        bounds.planar_west,
        bounds.planar_east,
        bounds.planar_south,
        bounds.planar_north,
        case when bounds.crosses
            or poles.south
            or poles.north then
            -180
        else
            bounds.planar_west
        end as west,
        case when bounds.crosses
            or poles.south
            or poles.north then
            180
        else
            bounds.planar_east
        end as east,
        case when poles.south
            or bounds.repaired_south then
            -90
        else
            bounds.arc_south
        end as south,
        case when poles.north
            or bounds.repaired_north then
            90
        else
            bounds.arc_north
        end as north
    from
        bounds
        cross join poles
)
select
    st_makeenvelope(greatest(reach.west - 1e-6, -180), greatest(reach.south - 1e-6, -90), least(reach.east + 1e-6, 180), least(reach.north + 1e-6, 90), 4326)
from
    reach
where
    greatest(reach.planar_west - reach.west, reach.planar_south - reach.south, reach.east - reach.planar_east, reach.north - reach.planar_north) > 5e-7);

-- The `ST_MakeValid` form of `written`, NULL when it is valid, as a write
-- stores it beside the written geometry.
create function encoded_geometry_conversion.valid_of (written geometry)
    returns geometry
    language sql
    immutable
    parallel safe
    return case when st_isvalid(written) then
        null
    else
        st_makevalid(written)
    end;

-- The JSON text `written` with every array or object nested deeper than the
-- position of a MultiPolygon written as `null`, the top-level object counted
-- as depth 1, so a position, at depth 5, is the deepest container kept. The
-- `type`, `coordinates`, `bbox` and `id` of a string lie within that depth,
-- and a release passed over every deeper container unread, however deep it
-- nests, where the JSON functions of the server read only as deep as their
-- stack allows. The text is one JSON value, as a release admitted it, so a
-- quotation mark no backslash escapes opens or closes a string, and a
-- backslash in a string escapes the character after it. PL/pgSQL, as the
-- reading of each character depends on the characters before it.
create function encoded_geometry_conversion.shallow_text (written text)
    returns text
    language plpgsql
    immutable
    parallel safe
    as $$
declare
    deepest_kept constant integer := 5;
    symbol text;
    depth integer := 0;
    in_string boolean := false;
    escaping boolean := false;
    kept text[] := '{}';
begin
    foreach symbol in array string_to_array(written, null)
    loop
        if in_string then
            if depth <= deepest_kept then
                kept := array_append(kept, symbol);
            end if;
            if escaping then
                escaping := false;
            elsif symbol = e'\\' then
                escaping := true;
            elsif symbol = '"' then
                in_string := false;
            end if;
        elsif symbol = '[' or symbol = '{' then
            depth := depth + 1;
            if depth <= deepest_kept then
                kept := array_append(kept, symbol);
            elsif depth = deepest_kept + 1 then
                kept := array_append(kept, 'null');
            end if;
        elsif symbol = ']' or symbol = '}' then
            if depth <= deepest_kept then
                kept := array_append(kept, symbol);
            end if;
            depth := depth - 1;
        else
            in_string := symbol = '"';
            if depth <= deepest_kept then
                kept := array_append(kept, symbol);
            end if;
        end if;
    end loop;
    return array_to_string(kept, '');
end
$$;

-- The JSON text `written` read as JSON with every escape of a NUL character
-- or of a surrogate no other escape pairs replaced by `kept`, in which the
-- escape a match keeps as written is the first group and the four digits of
-- an escape it sets aside are the second. The text is matched escape by
-- escape, the longest at each backslash first, so an escaped backslash is
-- never read as the start of an escape: every two-character escape, a pair of
-- surrogate escapes and every other escape of a character is kept. The
-- opening brackets and braces of a text together bound how deep it nests,
-- and a text holding more than 1,000 of them is read as `shallow_text` writes
-- it, so the server's JSON functions never read a text deeper than their
-- stack allows.
create function encoded_geometry_conversion.readable_json (written text, kept text)
    returns json
    language sql
    immutable
    parallel safe
    return regexp_replace(
        case when length(written) - length(translate(written, '[{', '')) <= 1000 then
            written
        else
            encoded_geometry_conversion.shallow_text(written)
        end, e'(\\\\[^u]|\\\\u[dD][89abAB][0-9a-fA-F]{2}\\\\u[dD][c-fC-F][0-9a-fA-F]{2}|\\\\u(?!0000)(?![dD][89a-fA-F])[0-9a-fA-F]{4})|\\\\u(0000|[dD][89a-fA-F][0-9a-fA-F]{2})', kept, 'g')::json;

-- The geometry the JSON text `written` encodes, read from its `type` and its
-- `coordinates` alone, so no `crs` or other member steers the reading, in
-- WGS 84, each position keeping the altitude it carries. Every number is read
-- as the double nearest it, as a release read it. `ST_GeomFromGeoJSON` reads
-- an integer as a 64-bit integer, clamped to that range, and any other
-- number as the nearest double, so every integer of `coordinates` is given
-- the exponent `e0` first. An integer is a run of digits, signed or not,
-- after a bracket, a comma or whitespace and before no point, exponent or
-- digit, so no digit of a fraction or an exponent is one. Every release
-- admitted numbers alone as positions, so `coordinates` holds nothing else
-- but brackets, commas and whitespace.
create function encoded_geometry_conversion.geometry_of (written text)
    returns geometry
    language sql
    stable
    parallel safe
    return (
        select
            st_setsrid(st_geomfromgeojson(json_build_object('type', source.geojson -> 'type', 'coordinates', regexp_replace((source.geojson -> 'coordinates')::text, '(\[|,|\s)(-?[0-9]+)(?![.eE0-9])', '\1\2e0', 'g')::json)), 4326)
        from (
            select
                encoded_geometry_conversion.readable_json(written, e'\\1\\2') as geojson) as source);

-- The double a write reads the JSON number `number` as: the nearest one, and
-- the zero of its sign for a number that rounds to zero, which the input of
-- `float8` refuses. A release refused a number past the greatest double. Its
-- plans are generic, and its `set` clause keeps any query from inlining it: a
-- plan made with a caller's values folds the cast of a text the validity test
-- refuses, and the cast then fails the statement.
create function encoded_geometry_conversion.nearest_double (number text)
    returns float8
    language sql
    stable
    parallel safe
    set plan_cache_mode = force_generic_plan
    return case when pg_input_is_valid(number, 'float8') then
        number::float8
    when left(number, 1) = '-' then
        '-0'::float8
    else
        0
    end;

-- The members a write keeps beside the geometry the JSON text `written`
-- encodes, in the expanded form a write stores: its `id` as the node's `@id`,
-- as written, when it is a string other than the NGSI-LD Null, and its
-- `bbox` as a list of the doubles a write reads its numbers as; NULL when it
-- has neither. The text is read twice, a set-aside escape written as its four
-- digits once and as them twice, eight digits, the other time. An `id`
-- holding such an escape reads otherwise in the two, and is not kept, as
-- `jsonb` holds no such character and no write can store it. No other member
-- reads as `id` in either, as a name holding such an escape holds four digits
-- or more where the text holds the escape.
create function encoded_geometry_conversion.members_of (written text)
    returns jsonb
    language sql
    stable
    parallel safe
    return (
        select
            nullif(
                case when (source.marked -> 'id')::text = (source.doubled -> 'id')::text
                    and json_typeof(source.marked -> 'id') = 'string'
                    and (source.marked -> 'id')::text::jsonb <> '"urn:ngsi-ld:null"'::jsonb then
                    jsonb_build_object('@id', (source.marked -> 'id')::text::jsonb)
                else
                    '{}'::jsonb
                end || case when json_typeof(source.marked -> 'bbox') = 'array' then
                    jsonb_build_object('https://purl.org/geojson/vocab#bbox', jsonb_build_array(jsonb_build_object('@list', (
                                    select
                                        jsonb_agg(jsonb_build_object('@value', encoded_geometry_conversion.nearest_double(item.number::text)) order by item.position)
                                    from json_array_elements(source.marked -> 'bbox')
                                    with ordinality as item (number, position)))))
                else
                    '{}'::jsonb
                end, '{}'::jsonb)
        from (
            select
                encoded_geometry_conversion.readable_json(written, e'\\1\\2') as marked,
                encoded_geometry_conversion.readable_json(written, e'\\1\\2\\2') as doubled) as source);

-- `element` with its GeoProperty value converted when that value is a JSON
-- string: the geometry the string encodes, with the members a write keeps
-- beside it. PL/pgSQL, as it replaces fields of a composite value.
create function encoded_geometry_conversion.converted_element (element sub_attribute)
    returns sub_attribute
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if element.attribute_kind = 3 and element.value_kind = 2 then
        element.value_kind := 4;
        element.value_geometry := encoded_geometry_conversion.geometry_of(element.value_string);
        element.value_geometry_members := encoded_geometry_conversion.members_of(element.value_string);
        element.value_string := null;
        element.value_language := null;
        element.value_datatype_key := null;
    end if;
    return element;
end
$$;

-- The sub-attributes `elements` of an instance, each converted, in their
-- order. `strict`, as the body would turn an absent tree into an empty one.
create function encoded_geometry_conversion.converted_elements (elements sub_attribute[])
    returns sub_attribute[]
    language sql
    stable
    strict
    parallel safe
    return array (
        select
            encoded_geometry_conversion.converted_element(elements[position])
        from
            generate_subscripts(elements, 1) as position
        order by
            position);

-- `instance` with its GeoProperty value converted when that value is a JSON
-- string, held in `value_string` or past its bound in `value_long_text`, and
-- with its sub-attributes converted. PL/pgSQL, as it replaces fields of a
-- composite value.
create function encoded_geometry_conversion.converted_instance (instance attribute_instance_record)
    returns attribute_instance_record
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if instance.attribute_kind = 3 and instance.value_kind = 2 then
        instance.value_kind := 4;
        instance.value_geometry := encoded_geometry_conversion.geometry_of(coalesce(instance.value_string, instance.value_long_text));
        instance.value_geometry_members := encoded_geometry_conversion.members_of(coalesce(instance.value_string, instance.value_long_text));
        instance.value_string := null;
        instance.value_long_text := null;
        instance.value_language := null;
        instance.value_datatype_key := null;
    end if;
    instance.sub_attributes := encoded_geometry_conversion.converted_elements(instance.sub_attributes);
    return instance;
end
$$;

-- The top-level instances `instances` of a state, each converted, in their
-- order. `strict`, as the body would turn an absent list into an empty one.
create function encoded_geometry_conversion.converted_instances (instances attribute_instance_record[])
    returns attribute_instance_record[]
    language sql
    stable
    strict
    parallel safe
    return array (
        select
            encoded_geometry_conversion.converted_instance(instances[position])
        from
            generate_subscripts(instances, 1) as position
        order by
            position);

-- `state` with every instance converted. PL/pgSQL, as it replaces a field of
-- a composite value.
create function encoded_geometry_conversion.converted_state (state entity_state_record)
    returns entity_state_record
    language plpgsql
    stable
    parallel safe
    as $$
begin
    state.instances := encoded_geometry_conversion.converted_instances(state.instances);
    return state;
end
$$;

-- Whether `state` holds a GeoProperty value written as a JSON string, as a
-- top-level instance or among the sub-attributes of one.
create function encoded_geometry_conversion.state_holds_string (state entity_state_record)
    returns boolean
    language sql
    immutable
    parallel safe
    return exists (
        select
        from
            unnest((state).instances) as instance
        where (instance.attribute_kind = 3
            and instance.value_kind = 2)
        or exists (
            select
            from
                unnest(instance.sub_attributes) as element
            where
                element.attribute_kind = 3
                and element.value_kind = 2));

-- A change a respond-async job owes with each of its states converted when
-- it holds a string. PL/pgSQL, as it replaces fields of a composite value.
create function pg_temp.converted_pending_change_event (event pending_change_event)
    returns pending_change_event
    language plpgsql
    stable
    parallel safe
    as $$
begin
    if encoded_geometry_conversion.state_holds_string(event.entity_snapshot) then
        event.entity_snapshot := encoded_geometry_conversion.converted_state(event.entity_snapshot);
    end if;
    if encoded_geometry_conversion.state_holds_string(event.previous_snapshot) then
        event.previous_snapshot := encoded_geometry_conversion.converted_state(event.previous_snapshot);
    end if;
    return event;
end
$$;

-- An entry of a temporal append intent with its sub-attributes converted. A
-- top-level entry holds the positions of a string, never its text. PL/pgSQL,
-- as it replaces a field of a composite value.
create function pg_temp.converted_temporal_entry (entry temporal_entry)
    returns temporal_entry
    language plpgsql
    stable
    parallel safe
    as $$
begin
    entry.sub_attributes := encoded_geometry_conversion.converted_elements(entry.sub_attributes);
    return entry;
end
$$;

update
    pending_side_effects
set
    events = array (
        select
            pg_temp.converted_pending_change_event(events[position])
        from
            generate_subscripts(events, 1) as position
        order by
            position)
    where
        exists (
            select
            from
                unnest(events) as queued
            where
                encoded_geometry_conversion.state_holds_string(queued.entity_snapshot)
                or encoded_geometry_conversion.state_holds_string(queued.previous_snapshot));

update
    temporal_append_intents
set
    entries = array (
        select
            pg_temp.converted_temporal_entry(entries[position])
        from
            generate_subscripts(entries, 1) as position
        order by
            position)
    where
        exists (
            select
            from
                unnest(entries) as entry
            cross join unnest(entry.sub_attributes) as element
        where
            element.attribute_kind = 3
            and element.value_kind = 2);

drop function pg_temp.converted_pending_change_event, pg_temp.converted_temporal_entry;
