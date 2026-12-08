#!/usr/bin/env bash
# usage: settings-check.sh IMAGE [docker-run-args...]
# Starts IMAGE under container limits and asserts the settings the entrypoint
# and timescaledb-tune produce. Extra arguments go to every `docker run`.
set -Eeuo pipefail

image="$1"
shift
run_args=( "$@" )
prefix="settings-check-$$"
volume="$prefix-data"
containers=()
failures=0
mounts="$(mktemp -d)"
chmod 755 "$mounts"

cleanup() {
	if [ "${#containers[@]}" -gt 0 ]; then
		docker rm -f -v "${containers[@]}" > /dev/null 2>&1 || :
	fi
	docker volume rm -f "$volume" > /dev/null 2>&1 || :
	rm -rf "$mounts"
}
trap cleanup EXIT

# usage: wait_for CONTAINER STATE COMMAND [ARGS...]
# Runs COMMAND every half second until it succeeds. Fails the check with the
# container's log when the container stops first or 60s pass.
wait_for() {
	local container="$1" state="$2"
	shift 2
	for _ in $(seq 1 120); do
		if "$@"; then
			return 0
		fi
		if [ "$(docker inspect -f '{{.State.Running}}' "$container")" != true ]; then
			docker logs "$container" >&2
			printf 'FAIL %s exited before it was %s\n' "$container" "$state" >&2
			exit 1
		fi
		sleep 0.5
	done
	docker logs "$container" >&2
	printf 'FAIL %s not %s after 60s\n' "$container" "$state" >&2
	exit 1
}

# usage: is_healthy CONTAINER
is_healthy() {
	[ "$(docker inspect -f '{{.State.Health.Status}}' "$1")" = healthy ]
}

# usage: wait_ready CONTAINER
# Waits for the image's health check, which probes over TCP and so never passes
# the socket-only server of first-start initialisation. A probe of its own here
# would log a failed connection the health check assertions count.
wait_ready() {
	wait_for "$1" healthy is_healthy "$1"
}

# usage: wait_accepting CONTAINER
# Waits for the real server by probing it over TCP, for a container whose
# health check never passes.
wait_accepting() {
	wait_for "$1" 'accepting connections' \
		docker exec -u postgres "$1" pg_isready -q -h 127.0.0.1 -U andromeda -d andromeda
}

# usage: start NAME [docker-run-args...] -- [server-args...]
start() {
	local name="$prefix-$1"
	shift
	local docker_args=()
	while [ "$1" != -- ]; do
		docker_args+=( "$1" )
		shift
	done
	shift
	containers+=( "$name" )
	docker run -d --name "$name" -e POSTGRES_PASSWORD=check \
		"${run_args[@]}" "${docker_args[@]}" "$image" postgres "$@" > /dev/null
	wait_ready "$name"
}

# usage: sql_in NAME ROLE DATABASE QUERY
sql_in() {
	docker exec -u postgres "$prefix-$1" psql -U "$2" -d "$3" -XAtq -c "$4"
}

# usage: sql_as NAME ROLE QUERY
# Connects to the role's own database, as psql does with no -d.
sql_as() {
	docker exec -u postgres "$prefix-$1" psql -U "$2" -XAtq -c "$3"
}

# usage: sql NAME QUERY
sql() {
	sql_as "$1" andromeda "$2"
}

# usage: databases NAME ROLE DATABASE; prints every database name, comma-separated.
databases() {
	sql_in "$1" "$2" "$3" "SELECT string_agg(datname, ',' ORDER BY datname) FROM pg_database"
}

# usage: tuned NAME SETTING [timescaledb-tune-args...]
# Prints in base units what timescaledb-tune recommends for SETTING with the
# given arguments, the way the entrypoint runs it.
tuned() {
	local name="$1" setting="$2"
	shift 2
	docker exec -u postgres "$prefix-$name" sh -c \
		'timescaledb-tune --conf-path="$PGDATA/postgresql.conf" --out-path=/tmp/tuned.conf --yes --quiet --color=false "$@" > /dev/null 2>&1' \
		sh "$@"
	local value
	value="$(docker exec "$prefix-$name" sed -n "s/^$setting = \([0-9a-zA-Z]*\).*/\1/p" /tmp/tuned.conf)"
	sql "$name" "SELECT pg_size_bytes('$value') / 1048576"
}

# usage: setting_mb NAME SETTING
setting_mb() {
	sql "$1" "SELECT pg_size_bytes(current_setting('$2')) / 1048576"
}

# usage: sourcefile NAME SETTING
sourcefile() {
	sql "$1" "SELECT coalesce(sourcefile, source) FROM pg_settings WHERE name = '$2'"
}

# usage: expect LABEL ACTUAL EXPECTED
expect() {
	if [ "$2" = "$3" ]; then
		printf 'ok   %s\n' "$1"
	else
		printf 'FAIL %s: got %s, want %s\n' "$1" "$2" "$3"
		failures=$(( failures + 1 ))
	fi
}

# usage: expect_true LABEL VALUE; VALUE is 1 when the condition holds.
expect_true() {
	if [ "$2" = 1 ]; then
		printf 'ok   %s\n' "$1"
	else
		printf 'FAIL %s\n' "$1"
		failures=$(( failures + 1 ))
	fi
}

# usage: logs_mention NAME TEXT; prints yes or no.
logs_mention() {
	local log
	log="$(docker logs "$prefix-$1" 2>&1)"
	if [[ "$log" == *"$2"* ]]; then
		printf 'yes'
	else
		printf 'no'
	fi
}

# usage: scheduler_started NAME; prints yes once a TimescaleDB scheduler runs
# on the server, or no after the launcher's 60s poll has passed without one.
scheduler_started() {
	for _ in $(seq 1 90); do
		if [ "$(sql "$1" "SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'TimescaleDB Background Worker Scheduler'")" -gt 0 ]; then
			printf 'yes'
			return
		fi
		sleep 1
	done
	printf 'no'
}

# usage: orphans_ended NAME; prints how many children of the orphaning probe
# have ended.
orphans_ended() {
	docker exec "$prefix-$1" sh -c 'cat /tmp/orphan-parents 2> /dev/null | wc -l'
}

# usage: exit_code NAME; prints the exit code of a container that stops within
# 60s, or running.
exit_code() {
	for _ in $(seq 1 120); do
		if [ "$(docker inspect -f '{{.State.Running}}' "$prefix-$1")" != true ]; then
			docker inspect -f '{{.State.ExitCode}}' "$prefix-$1"
			return
		fi
		sleep 0.5
	done
	printf 'running'
}

budget_warning='warning: memory ceilings'

# The values below are what this tuner version writes, and the entrypoint derives
# its own settings from them, so another version fails the check.
tuner_version="$(docker run --rm --entrypoint timescaledb-tune "${run_args[@]}" "$image" --version | awk '{ print $2 }')"
expect 'timescaledb-tune version' "$tuner_version" 0.19.1

# The tag names the base image's PostgreSQL, which PG_VERSION records.
expect 'the server is the base image'"'"'s PostgreSQL' \
	"$(docker run --rm --entrypoint sh "${run_args[@]}" "$image" -c 'dpkg-query -W -f "\${Version}" postgresql-18')" \
	"$(docker run --rm --entrypoint printenv "${run_args[@]}" "$image" PG_VERSION)"

start limits-2g --memory 2g --cpus 2 --
# timescaledb-tune: shared_buffers 25% and effective_cache_size 75% of memory.
expect '2g max_connections defaults to 250' "$(sql limits-2g 'SHOW max_connections')" 250
expect '2g shared_buffers' "$(setting_mb limits-2g shared_buffers)" 512
expect '2g effective_cache_size' "$(setting_mb limits-2g effective_cache_size)" 1536
expect '2g max_parallel_workers' "$(sql limits-2g 'SHOW max_parallel_workers')" 2
expect '2g io_workers' "$(sql limits-2g 'SHOW io_workers')" 3
# 5% of 2048MB over the tuner's 10 workers is 10MB, below the 32MB floor.
expect '2g autovacuum_work_mem' "$(setting_mb limits-2g autovacuum_work_mem)" 32
# A 32nd of 512MB shared_buffers is 16MB, raised to the 32MB floor.
expect '2g wal_buffers' "$(setting_mb limits-2g wal_buffers)" 32
expect '2g timescaledb.max_background_workers turned off' \
	"$(sql limits-2g 'SHOW timescaledb.max_background_workers')" 0
# The tuner's sizing without TimescaleDB's background workers, 2 CPUs plus 3.
expect '2g max_worker_processes' "$(sql limits-2g 'SHOW max_worker_processes')" 5
# The tuner's 3276kB for 250 connections would make the ceilings about 2688MB
# (512MB + 250 x 3276kB x 2 + 10 x 32MB + 256MB). What the rest leaves, over 250
# connections' hash tables: (2048MB - 512MB - 10 x 32MB - 256MB) / (250 x 2).
expect_true '2g work_mem below the tuner'"'"'s' \
	"$(( $(sql limits-2g "SELECT pg_size_bytes(current_setting('work_mem'))") < $(tuned limits-2g work_mem --memory=2048MB --cpus=2 --max-conns=250) * 1048576 ))"
expect '2g work_mem fits the memory' "$(sql limits-2g "SELECT pg_size_bytes(current_setting('work_mem')) / 1024")" 1966
expect '2g logs no memory budget warning' "$(logs_mention limits-2g "$budget_warning")" no
expect '2g the init and the server hold no POSTGRES_ variable in their environment' \
	"$(docker exec -u postgres "$prefix-limits-2g" sh -c 'for pid in 1 "$(head -n 1 "$PGDATA/postmaster.pid")"; do tr "\0" "\n" < "/proc/$pid/environ"; done | grep -c "^POSTGRES_"' || :)" 0
# Docker's default /dev/shm is 64MB.
expect '2g logs the /dev/shm warning' "$(logs_mention limits-2g 'warning: /dev/shm holds 64MB')" yes

expect 'andromeda is a superuser' "$(sql limits-2g "SELECT rolsuper FROM pg_roles WHERE rolname = 'andromeda'")" t
expect 'no postgres role' "$(sql limits-2g "SELECT count(*) FROM pg_roles WHERE rolname = 'postgres'")" 0
expect 'psql -U andromeda lands in andromeda' "$(sql limits-2g 'SELECT current_database()')" andromeda
expect 'postgres is renamed to andromeda' "$(databases limits-2g andromeda andromeda)" andromeda,template0,template1
# A healthy container has had a probe reach the real server, which logs the
# role or database a connection names when it does not exist.
expect 'the health check connects as andromeda to andromeda' "$(logs_mention limits-2g 'does not exist')" no

# TimescaleDB registers its settings only in a database holding the extension.
sql limits-2g 'CREATE EXTENSION IF NOT EXISTS timescaledb' > /dev/null
if docker exec "$prefix-limits-2g" sh -c 'ls "$(pg_config --pkglibdir)" | grep -q "^timescaledb-tsl-"'; then
	license=timescale
else
	license=apache
fi
expect "timescaledb.license matches the installed edition" "$(sql limits-2g 'SHOW timescaledb.license')" "$license"
expect 'no TimescaleDB scheduler runs in a database holding the extension' \
	"$(sql limits-2g "SELECT count(*) FROM pg_stat_activity WHERE backend_type LIKE 'TimescaleDB%'")" 0
expect 'the TimescaleDB launcher stops at start' \
	"$(logs_mention limits-2g 'TimescaleDB background worker is set to 0')" yes
# dpkg writes the Toolkit's version as 1:1.30.0~debian13: an epoch, then the
# upstream version, then the distribution suffix.
toolkit_version="$(docker exec "$prefix-limits-2g" dpkg-query -W -f '${Version}' timescaledb-toolkit-postgresql-18 2> /dev/null || :)"
toolkit_version="${toolkit_version#*:}"
toolkit_version="${toolkit_version%%~*}"
if [ "$license" = timescale ]; then
	expect 'TimescaleDB Toolkit version' "$toolkit_version" 1.30.0
else
	expect 'the apache edition ships no TimescaleDB Toolkit' "$toolkit_version" ''
fi
# Creating an extension loads its library, which fails on a missing symbol when
# the package was built against a later PostgreSQL minor release.
extensions=(postgis pg_repack)
if [ "$license" = timescale ]; then
	extensions+=(timescaledb_toolkit)
fi
for extension in "${extensions[@]}"; do
	expect "$extension loads at the version the image ships" \
		"$(sql limits-2g "CREATE EXTENSION IF NOT EXISTS $extension; SELECT extversion = default_version FROM pg_extension JOIN pg_available_extensions ON name = extname WHERE extname = '$extension'" 2>&1)" t
done
# PostGIS transforms through PROJ, repairs through GEOS and measures on the
# spheroid through GeographicLib, libraries its package links rather than
# carries. 15 degrees east is 6378137 m x 15 x pi / 180 in Web Mercator.
expect 'PostGIS transforms through PROJ' \
	"$(sql limits-2g 'SELECT round(ST_X(ST_Transform(ST_SetSRID(ST_MakePoint(15, 46), 4326), 3857)))')" 1669792
expect 'PostGIS repairs a self-intersecting polygon through GEOS' \
	"$(sql limits-2g "SELECT ST_IsValid(ST_MakeValid('POLYGON((0 0, 1 1, 1 0, 0 1, 0 0))'::geometry))" 2> /dev/null)" t
expect 'PostGIS measures a degree of longitude at 46 degrees north on the WGS 84 spheroid' \
	"$(sql limits-2g "SELECT round(ST_Distance('POINT(15 46)'::geography, 'POINT(16 46)'::geography))")" 77463
# The broker updates the extensions of a tenant an earlier release created, so
# the image keeps the TimescaleDB library and an update path from each version
# a supported release shipped: TimescaleDB 2.31.0 and 2.32.1, and PostGIS
# 3.6.4. Until the update, every session in such a tenant's database loads that
# release's library, so an image without it cannot serve the tenant at all.
for version in 2.31.0 2.32.1; do
	database="release_timescaledb_${version//./_}"
	sql limits-2g "CREATE DATABASE $database" > /dev/null
	expect "the image loads the TimescaleDB $version library a supported release shipped" \
		"$(sql_in limits-2g andromeda "$database" "CREATE EXTENSION timescaledb VERSION '$version'; SELECT extversion FROM pg_extension WHERE extname = 'timescaledb'" 2>&1)" "$version"
	expect "a database at TimescaleDB $version updates to the version the image ships" \
		"$(sql_in limits-2g andromeda "$database" "ALTER EXTENSION timescaledb UPDATE; SELECT extversion = default_version FROM pg_extension JOIN pg_available_extensions ON name = extname WHERE extname = 'timescaledb'" 2>&1)" t
done
expect 'PostGIS has an update path from 3.6.4 to the version the image ships' \
	"$(sql limits-2g "SELECT count(*) FROM pg_extension_update_paths('postgis') JOIN pg_available_extensions ON name = 'postgis' WHERE source = '3.6.4' AND target = default_version AND path IS NOT NULL")" 1
expect 'pg_stat_statements.max' "$(sql limits-2g 'SHOW pg_stat_statements.max')" 20000
expect 'autovacuum_naptime overrides the tuner' "$(sql limits-2g 'SHOW autovacuum_naptime')" 1min
policy_keys="$(docker exec "$prefix-limits-2g" sed -n 's/^\([a-z_.]*\) = .*/\1/p' /etc/postgresql/andromeda.conf.d/10-andromeda.conf)"
for key in $policy_keys; do
	file="$(sourcefile limits-2g "$key")"
	expect "policy $key from 10-andromeda.conf" "${file##*/}" 10-andromeda.conf
done
for key in autovacuum_work_mem io_workers temp_file_limit wal_buffers max_wal_size min_wal_size work_mem \
	max_worker_processes timescaledb.max_background_workers; do
	file="$(sourcefile limits-2g "$key")"
	expect "derived $key from andromeda-derived.conf" "${file##*/}" andromeda-derived.conf
done
expect 'io_combine_limit left at default' "$(sql limits-2g "SELECT source FROM pg_settings WHERE name = 'io_combine_limit'")" default
expect 'reserved_connections' "$(sql limits-2g 'SHOW reserved_connections')" 3
expect 'idle_session_timeout' "$(sql limits-2g 'SHOW idle_session_timeout')" 1h
for key in synchronous_commit wal_log_hints autovacuum_vacuum_cost_delay; do
	expect "$key left at default" "$(sql limits-2g "SELECT source FROM pg_settings WHERE name = '$key'")" default
done

# 48MB differs from the work_mem the entrypoint derives for 2GB.
sql limits-2g "ALTER SYSTEM SET work_mem = '48MB'"
docker restart "$prefix-limits-2g" > /dev/null
wait_ready "$prefix-limits-2g"
expect 'ALTER SYSTEM work_mem survives re-tuning' "$(setting_mb limits-2g work_mem)" 48
file="$(sourcefile limits-2g work_mem)"
expect 'ALTER SYSTEM work_mem from postgresql.auto.conf' "${file##*/}" postgresql.auto.conf
# 512MB + 250 x 48MB x 2 + 10 x 32MB + 256MB.
expect 'the memory budget counts ALTER SYSTEM values' \
	"$(logs_mention limits-2g "$budget_warning of 25088MB exceed the 2048MB available")" yes

# A runner can have fewer than 4 CPUs, which Docker refuses as --cpus, and less
# than 8GB of memory, which caps the cgroup limit. The overrides give the tuner
# both on any host.
start limits-8g --memory 8g --cpus 2 -e TS_TUNE_MEMORY=8GB -e TS_TUNE_NUM_CPUS=4 --
expect '8g shared_buffers' "$(setting_mb limits-8g shared_buffers)" 2048
expect '8g max_connections defaults to 250' "$(sql limits-8g 'SHOW max_connections')" 250
# 8192MB - 2048MB - 10 x 40MB - 1024MB leaves more than the tuner's value for 250 connections.
expect '8g work_mem is the tuner'"'"'s' "$(setting_mb limits-8g work_mem)" \
	"$(tuned limits-8g work_mem --memory=8192MB --cpus=4 --max-conns=250)"
expect '8g max_parallel_workers' "$(sql limits-8g 'SHOW max_parallel_workers')" 4
# A 32nd of 2048MB shared_buffers, above the tuner's 16MB.
expect '8g wal_buffers' "$(setting_mb limits-8g wal_buffers)" 64
expect '8g logs no memory budget warning' "$(logs_mention limits-8g "$budget_warning")" no

start no-limits --
mem_total_mb="$(docker exec "$prefix-no-limits" awk '$1 == "MemTotal:" { print int($2 / 1024) }' /proc/meminfo)"
shared_kb="$(sql no-limits "SELECT pg_size_bytes(current_setting('shared_buffers')) / 1024")"
# Within 1MB: the tuner rounds a quarter of an odd MB count.
diff_kb=$(( shared_kb - mem_total_mb * 1024 / 4 ))
expect_true 'no limits shared_buffers is 25% of MemTotal' "$(( diff_kb >= -1024 && diff_kb <= 1024 ))"

start max-conns --memory 2g --cpus 2 -- -c max_connections=400
expect 'max_connections=400 written to postgresql.conf' \
	"$(docker exec "$prefix-max-conns" sh -c 'grep -c "^max_connections = 400" "$PGDATA/postgresql.conf"')" 1
# (2048MB - 512MB - 10 x 32MB - 256MB) / (400 x 2), below the tuner's value.
expect 'work_mem sized for 400 connections' "$(sql max-conns "SELECT pg_size_bytes(current_setting('work_mem')) / 1024")" 1228
expect_true 'work_mem for 400 connections below the tuner'"'"'s' \
	"$(( 1228 < $(tuned max-conns work_mem --memory=2048MB --cpus=2 --max-conns=400) * 1024 ))"

start bg-workers-tune --memory 2g --cpus 2 -e TS_TUNE_MAX_BG_WORKERS=tune --
expect 'TS_TUNE_MAX_BG_WORKERS=tune gives the tuner'"'"'s 16 background workers' \
	"$(sql bg-workers-tune 'SHOW timescaledb.max_background_workers')" 16
expect 'TS_TUNE_MAX_BG_WORKERS=tune max_worker_processes, 16 plus 2 CPUs plus 3' \
	"$(sql bg-workers-tune 'SHOW max_worker_processes')" 21
sql bg-workers-tune 'CREATE EXTENSION IF NOT EXISTS timescaledb' > /dev/null
expect 'a TimescaleDB scheduler runs once background workers are on' "$(scheduler_started bg-workers-tune)" yes

# Below the 16 the tuner accepts, which the entrypoint passes it instead.
start bg-workers-few --memory 2g --cpus 2 -e TS_TUNE_MAX_BG_WORKERS=4 --
expect 'TS_TUNE_MAX_BG_WORKERS=4 sets timescaledb.max_background_workers' \
	"$(sql bg-workers-few 'SHOW timescaledb.max_background_workers')" 4
expect 'TS_TUNE_MAX_BG_WORKERS=4 max_worker_processes, 4 plus 2 CPUs plus 3' \
	"$(sql bg-workers-few 'SHOW max_worker_processes')" 9

start bg-workers-many --memory 2g --cpus 2 -e TS_TUNE_MAX_BG_WORKERS=100 --
expect 'TS_TUNE_MAX_BG_WORKERS=100 sets timescaledb.max_background_workers' \
	"$(sql bg-workers-many 'SHOW timescaledb.max_background_workers')" 100
expect 'TS_TUNE_MAX_BG_WORKERS=100 max_worker_processes, 100 plus 2 CPUs plus 3' \
	"$(sql bg-workers-many 'SHOW max_worker_processes')" 105

containers+=( "$prefix-bg-workers-refused" )
docker run -d --name "$prefix-bg-workers-refused" -e POSTGRES_PASSWORD=check -e TS_TUNE_MAX_BG_WORKERS=many \
	"${run_args[@]}" "$image" postgres > /dev/null
expect 'TS_TUNE_MAX_BG_WORKERS refuses a value that is no count' "$(exit_code bg-workers-refused)" 1
expect 'the refusal names TS_TUNE_MAX_BG_WORKERS' \
	"$(logs_mention bg-workers-refused 'TS_TUNE_MAX_BG_WORKERS must be off, tune or a number of workers, got many')" yes

start ts-tune-memory --memory 4g -e TS_TUNE_MEMORY=1GB --
expect 'TS_TUNE_MEMORY overrides the cgroup limit' "$(setting_mb ts-tune-memory shared_buffers)" 256

start one-cpu --memory 1g --cpus 1 --
# The tuner writes no worker settings at one CPU, and the entrypoint writes
# the CPUs plus 3 worker processes at any count.
expect '1 CPU max_worker_processes' "$(sql one-cpu 'SHOW max_worker_processes')" 4
expect '1 CPU timescaledb.max_background_workers' "$(sql one-cpu 'SHOW timescaledb.max_background_workers')" 0
expect '1 CPU max_parallel_workers' "$(sql one-cpu 'SHOW max_parallel_workers')" 1
expect '1 CPU max_parallel_workers_per_gather' "$(sql one-cpu 'SHOW max_parallel_workers_per_gather')" 0
for key in max_worker_processes timescaledb.max_background_workers max_parallel_workers max_parallel_workers_per_gather; do
	file="$(sourcefile one-cpu "$key")"
	expect "1 CPU $key from andromeda-derived.conf" "${file##*/}" andromeda-derived.conf
done

# A 20GB volume holding pg_wal too: the tuner is told of a quarter of it.
start shared-wal --mount type=tmpfs,destination=/var/lib/postgresql,tmpfs-size=21474836480 --
expect 'shared pg_wal max_wal_size from a quarter of the volume' "$(setting_mb shared-wal max_wal_size)" \
	"$(tuned shared-wal max_wal_size --memory=2048MB --cpus=2 --wal-disk-size=5120MB)"
expect 'shared pg_wal min_wal_size from a quarter of the volume' "$(setting_mb shared-wal min_wal_size)" \
	"$(tuned shared-wal min_wal_size --memory=2048MB --cpus=2 --wal-disk-size=5120MB)"

start dedicated-wal --mount type=tmpfs,destination=/var/lib/postgresql,tmpfs-size=21474836480 \
	--mount type=tmpfs,destination=/var/lib/postgresql/wal,tmpfs-size=21474836480 \
	-e POSTGRES_INITDB_WALDIR=/var/lib/postgresql/wal --
expect 'dedicated pg_wal max_wal_size from the whole volume' "$(setting_mb dedicated-wal max_wal_size)" \
	"$(tuned dedicated-wal max_wal_size --memory=2048MB --cpus=2 --wal-disk-size=20480MB)"
expect 'dedicated pg_wal min_wal_size capped at 2GB' "$(setting_mb dedicated-wal min_wal_size)" 2048

start small-volume --mount type=tmpfs,destination=/var/lib/postgresql,tmpfs-size=4294967296 --
expect_true 'max_wal_size below a quarter of a 4GB volume' "$(( $(setting_mb small-volume max_wal_size) < 1024 ))"
data_kb="$(docker exec "$prefix-small-volume" sh -c 'df -Pk "$PGDATA" | awk "NR == 2 { print \$2 }"')"
expect 'temp_file_limit is 5% of the data volume' \
	"$(sql small-volume "SELECT setting FROM pg_settings WHERE name = 'temp_file_limit'")" $(( data_kb * 5 / 100 ))

# The tuner derives about 39GB and 19GB from a dedicated 64GB WAL volume;
# tmpfs reserves nothing up front.
start large-volume --mount type=tmpfs,destination=/var/lib/postgresql/wal,tmpfs-size=68719476736 \
	-e POSTGRES_INITDB_WALDIR=/var/lib/postgresql/wal --
expect 'max_wal_size capped at 16GB' "$(setting_mb large-volume max_wal_size)" 16384
expect 'min_wal_size capped at 2GB' "$(setting_mb large-volume min_wal_size)" 2048

start shm-1g --shm-size 1g --
expect 'a 1GB /dev/shm logs no /dev/shm warning' "$(logs_mention shm-1g 'warning: /dev/shm')" no

start custom-role -e POSTGRES_USER=custom --
expect 'POSTGRES_USER names the superuser' "$(sql_as custom-role custom "SELECT rolsuper FROM pg_roles WHERE rolname = 'custom'")" t
expect 'POSTGRES_USER names the initial database' "$(databases custom-role custom custom)" custom,template0,template1
expect 'POSTGRES_USER leaves no andromeda role' \
	"$(sql_as custom-role custom "SELECT count(*) FROM pg_roles WHERE rolname = 'andromeda'")" 0
expect 'the health check connects as POSTGRES_USER' "$(logs_mention custom-role 'does not exist')" no

start keep-postgres -e POSTGRES_DB=postgres --
expect 'POSTGRES_DB=postgres keeps the postgres database' "$(databases keep-postgres andromeda postgres)" postgres,template0,template1
expect 'the health check connects to POSTGRES_DB' "$(logs_mention keep-postgres 'does not exist')" no

mkdir -p "$mounts/initdb"
printf 'CREATE TABLE init_probe ();\n' > "$mounts/initdb/10-probe.sql"
chmod -R a+rX "$mounts/initdb"
start init-scripts -v "$mounts/initdb:/docker-entrypoint-initdb.d:ro" --
expect 'init scripts run in andromeda' "$(sql init-scripts "SELECT to_regclass('public.init_probe') IS NOT NULL")" t

printf 'fromfile' > "$mounts/user"
chmod a+r "$mounts/user"
# A file binds only onto a path the image leaves free; the base image owns /run/user as a directory.
start user-file -v "$mounts/user:/run/secrets/postgres-user:ro" -e POSTGRES_USER_FILE=/run/secrets/postgres-user --
expect 'POSTGRES_USER_FILE names the superuser' \
	"$(sql_as user-file fromfile "SELECT count(*) FROM pg_roles WHERE rolname = 'fromfile' AND rolsuper")" 1
expect 'the health check connects as the POSTGRES_USER_FILE role' "$(logs_mention user-file 'does not exist')" no

# The runtime kills a probe at its timeout, and what the probe started is left
# to PID 1. This probe's child outlives the timeout, records the parent it ends
# under and exits 2, as a pg_isready that got no response does. PostgreSQL
# restarts every backend when it reaps such a child, so the checkpointer keeps
# its process only if the server reaps none. The probe never passes, so the
# server is probed directly.
containers+=( "$prefix-orphaned-probe" )
docker run -d --name "$prefix-orphaned-probe" -e POSTGRES_PASSWORD=check --health-timeout 1s \
	--health-cmd 'bash -c "sleep 10; read -r _ _ _ parent _ < /proc/\$\$/stat; echo \$parent >> /tmp/orphan-parents; exit 2"; true' \
	"${run_args[@]}" "$image" postgres > /dev/null
wait_accepting "$prefix-orphaned-probe"
checkpointer="$(sql orphaned-probe "SELECT pid FROM pg_stat_activity WHERE backend_type = 'checkpointer'")"
# Probes start at least two seconds apart, so once two more children have
# ended, the first of them has been reaped.
ended="$(orphans_ended orphaned-probe)"
for _ in $(seq 1 120); do
	if [ "$(orphans_ended orphaned-probe)" -ge $(( ended + 2 )) ]; then
		break
	fi
	sleep 0.5
done
expect_true 'children of a probe killed at its timeout end while the server runs' \
	"$(( $(orphans_ended orphaned-probe) >= ended + 2 ))"
expect 'a probe killed at its timeout leaves its child to PID 1' \
	"$(docker exec "$prefix-orphaned-probe" sort -u /tmp/orphan-parents)" 1
expect 'the server reaps no child of a probe' "$(logs_mention orphaned-probe 'untracked child process')" no
expect 'a probe'"'"'s child that exits 2 restarts no backend' \
	"$(sql orphaned-probe "SELECT pid FROM pg_stat_activity WHERE backend_type = 'checkpointer'")" "$checkpointer"

# The tuner alone stays within budget (128kB work_mem for 400 connections in 1GB);
# a work_mem override undoes it.
start budget --memory 1g -- -c max_connections=400 -c work_mem=64MB
expect '1g with a 64MB work_mem override logs the memory budget warning' "$(logs_mention budget "$budget_warning")" yes

containers+=( "$prefix-volume" )
docker run -d --name "$prefix-volume" -e POSTGRES_PASSWORD=check -v "$volume:/var/lib/postgresql" \
	"${run_args[@]}" "$image" postgres > /dev/null
wait_ready "$prefix-volume"
docker stop "$prefix-volume" > /dev/null
# The stop signal reaches the server through the init. A server it did not
# reach is killed once the stop times out, and the container exits with 137.
expect 'docker stop shuts the server down' "$(docker inspect -f '{{.State.ExitCode}}' "$prefix-volume")" 0
conf_hash() {
	docker run --rm --entrypoint sh -v "$volume:/var/lib/postgresql" "${run_args[@]}" "$image" \
		-c 'sha256sum "$PGDATA/postgresql.conf"'
}
before="$(conf_hash)"
docker run --rm -v "$volume:/var/lib/postgresql" "${run_args[@]}" "$image" true
expect 'a command other than postgres leaves postgresql.conf unchanged' "$(conf_hash)" "$before"

if [ "$failures" -gt 0 ]; then
	printf '%s check(s) failed\n' "$failures"
	exit 1
fi
printf 'all checks passed\n'
