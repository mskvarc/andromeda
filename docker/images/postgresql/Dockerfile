# syntax=docker/dockerfile:1

FROM postgres:18.7-trixie

# The key packagecloud serves for the TimescaleDB repository, checked by
# fingerprint so a key swapped at the source fails the build.
ARG TIMESCALEDB_SIGNER_FINGERPRINT=1005FB68604CE9B8F6879CF759F18EDF47F24417
# The PGDG archive keeps every version PGDG main has dropped, so the pinned
# PostGIS and pg_repack versions stay installable after a newer release.
RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl gnupg; \
    key="$(mktemp)"; \
    curl -fsSL https://packagecloud.io/timescale/timescaledb/gpgkey -o "$key"; \
    fingerprint="$(gpg --show-keys --with-colons "$key" | awk -F: '$1 == "fpr" { print $10; exit }')"; \
    if [ "$fingerprint" != "$TIMESCALEDB_SIGNER_FINGERPRINT" ]; then \
        echo "TimescaleDB key fingerprint is '$fingerprint', expected '$TIMESCALEDB_SIGNER_FINGERPRINT'" >&2; \
        exit 1; \
    fi; \
    gpg --dearmor -o /usr/share/keyrings/timescaledb.gpg "$key"; \
    rm -f "$key"; \
    . /etc/os-release; \
    echo "deb [signed-by=/usr/share/keyrings/timescaledb.gpg] https://packagecloud.io/timescale/timescaledb/debian/ ${VERSION_CODENAME} main" \
        > /etc/apt/sources.list.d/timescaledb.list; \
    echo "deb [ signed-by=/usr/local/share/keyrings/postgres.gpg.asc ] https://apt-archive.postgresql.org/pub/repos/apt ${VERSION_CODENAME}-pgdg-archive main" \
        > /etc/apt/sources.list.d/pgdg-archive.list; \
    apt-get purge -y --auto-remove curl gnupg; \
    rm -rf /var/lib/apt/lists/*

# The release's versions. The broker updates each tenant database's extensions
# to these versions when it opens the tenant. The TimescaleDB package also
# carries the libraries of earlier releases, which a tenant database an earlier
# image created loads until that update, so the image keeps the library of
# every version a supported broker release's image shipped, and the settings
# check fails one without them. TimescaleDB 2.32.2 supports PostgreSQL up to
# 18.7, so the base image moves past 18.7 only after a later TimescaleDB. The
# maintenance controller drives pg_repack's SQL interface itself and only on the
# release line it was written for, so pg_repack is pinned like the others.
# timescaledb-tune, in timescaledb-tools, rewrites the server's settings on
# every start and the entrypoint derives more from them, so a full tag keeps its
# settings only with the tuner pinned too. The tsl edition's TimescaleDB Toolkit
# is pinned for the same reason as the extensions: a rebuild of a full tag ships
# the same one.
#
# The server stays the base image's: its packages are held, so a package built
# for a later PostgreSQL fails the build instead of upgrading the server under
# a tag that names the base image's version. PGDG rebuilds an extension for
# each PostgreSQL minor release, and a rebuild for a later minor may not run on
# this server, so PostGIS and pg_repack are pinned to the PGDG revision built
# for it: PostGIS 3.7.0's revision 2.pgdg13+1 and pg_repack 1.5.3's revision
# 3.pgdg13+1 are builds for 18.7.
#
# tini is the init the entrypoint runs the server under. It comes from the
# distribution at whatever version the base image's release carries, as the
# base image's own packages do.
ARG TIMESCALEDB_VERSION=2.32.2
ARG POSTGIS_VERSION=3.7.0
ARG POSTGIS_REVISION=2.pgdg13+1
ARG PG_REPACK_VERSION=1.5.3
ARG PG_REPACK_REVISION=3.pgdg13+1
ARG TIMESCALEDB_TUNE_VERSION=0.19.1
ARG TIMESCALEDB_TOOLKIT_VERSION=1.30.0
RUN set -eux; \
    apt-mark hold postgresql-18 postgresql-18-jit postgresql-client-18 libpq5; \
    apt-get update; \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        "postgresql-18-postgis-3=${POSTGIS_VERSION}+dfsg-${POSTGIS_REVISION}" \
        "postgresql-18-postgis-3-scripts=${POSTGIS_VERSION}+dfsg-${POSTGIS_REVISION}" \
        "postgresql-18-repack=${PG_REPACK_VERSION}-${PG_REPACK_REVISION}" \
        "timescaledb-2-postgresql-18=${TIMESCALEDB_VERSION}~*" \
        "timescaledb-2-loader-postgresql-18=${TIMESCALEDB_VERSION}~*" \
        "timescaledb-tools=${TIMESCALEDB_TUNE_VERSION}~*" \
        tini; \
    rm -rf /var/lib/apt/lists/*

# apache: strip the TSL module and skip the TSL-licensed toolkit. The license
# setting defaults to the TSL one, whose module is then missing, so the edition
# sets it in its own policy file.
ARG TIMESCALEDB_EDITION=tsl
RUN set -eux; \
    case "$TIMESCALEDB_EDITION" in \
        tsl) \
            apt-get update; \
            DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
                "timescaledb-toolkit-postgresql-18=1:${TIMESCALEDB_TOOLKIT_VERSION}~*"; \
            rm -rf /var/lib/apt/lists/* \
            ;; \
        apache) \
            rm -f "$(pg_config --pkglibdir)"/timescaledb-tsl-*.so; \
            mkdir -p /etc/postgresql/andromeda.conf.d; \
            echo "timescaledb.license = 'apache'" > /etc/postgresql/andromeda.conf.d/05-edition.conf \
            ;; \
        *) echo "TIMESCALEDB_EDITION must be 'tsl' or 'apache', got '$TIMESCALEDB_EDITION'" >&2; exit 1 ;; \
    esac

# timescaledb requires preloading.
RUN sed -ri "s/^[#]?\s*(shared_preload_libraries)\s*=\s*'(.*)'/\1 = 'timescaledb,pg_stat_statements,\2'/;s/,'/'/" \
    /usr/share/postgresql/postgresql.conf.sample

COPY andromeda.conf /etc/postgresql/andromeda.conf.d/10-andromeda.conf
COPY andromeda-entrypoint.sh /usr/local/bin/
RUN chmod +x /usr/local/bin/andromeda-entrypoint.sh
# A new ENTRYPOINT clears the CMD the base image declares.
ENTRYPOINT ["andromeda-entrypoint.sh"]
CMD ["postgres"]

# Probes over TCP: the server the entrypoint starts to initialise a new data
# directory listens on no TCP address, so the check passes only once the real
# server accepts connections. The probe connects as the superuser to the initial
# database, both resolved by the entrypoint's own environment setup: a role or
# database that does not exist would log a failed connection on every probe.
HEALTHCHECK --interval=10s --timeout=5s --start-period=2m --start-interval=1s --retries=3 \
    CMD ["bash", "-c", "source /usr/local/bin/andromeda-entrypoint.sh && andromeda_setup_env && pg_isready -q -h 127.0.0.1 -U \"$POSTGRES_USER\" -d \"$POSTGRES_DB\" || exit 1"]

# CI overrides licenses per edition.
LABEL org.opencontainers.image.title="PostgreSQL with PostGIS and TimescaleDB" \
      org.opencontainers.image.description="PostgreSQL 18 with PostGIS 3 and TimescaleDB 2, tuned for high-throughput time-series ingest" \
      org.opencontainers.image.authors="Matej Škvarč <matej@skvarc.com>" \
      org.opencontainers.image.vendor="Matej Škvarč" \
      org.opencontainers.image.base.name="docker.io/library/postgres:18.7-trixie" \
      org.opencontainers.image.licenses="PostgreSQL AND GPL-2.0-or-later AND Apache-2.0 AND LicenseRef-Timescale"
