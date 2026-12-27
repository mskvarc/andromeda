//! The tenant schema as each stable release sealed it.
//!
//! A sealed migration never changes, so the embedded migrations up to the
//! last one a release sealed build exactly the schema a tenant of that release
//! holds, in `public` and in every Snapshot branch schema alike. A rehearsal
//! brings a schema there with the broker's own migrators, recorded in the
//! ledgers the broker reads, so the upgrade resumes where a deployed tenant of
//! that release resumes.

use andromeda_postgresql_context_store::migration_set::migration_version::MigrationVersion;

/// A stable release whose sealed schema a rehearsal starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealedRelease {
    /// v1.0.0, the first release to seal migrations, from the first one on.
    V1_0_0,
    /// v1.1.0, which sealed the migrations written after v1.0.0.
    V1_1_0,
    /// v1.1.1, which sealed the migrations written after v1.1.0.
    V1_1_1,
    /// v1.1.2, which sealed the migrations written after v1.1.1.
    V1_1_2,
}

impl SealedRelease {
    /// The highest migration version the release sealed.
    #[must_use]
    pub const fn last_migration(self) -> MigrationVersion {
        match self {
            SealedRelease::V1_0_0 => MigrationVersion::new(30),
            SealedRelease::V1_1_0 => MigrationVersion::new(48),
            SealedRelease::V1_1_1 => MigrationVersion::new(58),
            SealedRelease::V1_1_2 => MigrationVersion::new(79),
        }
    }

    /// The last branch migration the release sealed: every Snapshot branch
    /// schema of a tenant of the release holds the branch migrations through
    /// it. For v1.0.0 that is the notification queue, for v1.1.0 the delivery
    /// holds without a stored probe, for v1.1.1 the value object instances by
    /// attribute, for v1.1.2 the conversion of literals of a datatype of their
    /// own.
    #[must_use]
    pub const fn last_branch_migration(self) -> MigrationVersion {
        match self {
            SealedRelease::V1_0_0 => MigrationVersion::new(22),
            SealedRelease::V1_1_0 => MigrationVersion::new(48),
            SealedRelease::V1_1_1 => MigrationVersion::new(58),
            SealedRelease::V1_1_2 => MigrationVersion::new(75),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::release_schema::SealedRelease;
    use andromeda_postgresql_context_store::migration_set::{branch::branch_migrations, migration_version::MigrationVersion};
    use pretty_assertions::assert_eq;

    /// Every sealed release a rehearsal starts from.
    const RELEASES: [SealedRelease; 4] = [SealedRelease::V1_0_0, SealedRelease::V1_1_0, SealedRelease::V1_1_1, SealedRelease::V1_1_2];

    /// The seal ledger as committed.
    const LEDGER: &str = include_str!("../../../migrations/seal-ledger.toml");

    /// The version the seal ledger names `release` by.
    const fn ledger_version(release: SealedRelease) -> &'static str {
        match release {
            SealedRelease::V1_0_0 => "v1.0.0",
            SealedRelease::V1_1_0 => "v1.1.0",
            SealedRelease::V1_1_1 => "v1.1.1",
            SealedRelease::V1_1_2 => "v1.1.2",
        }
    }

    /// The highest migration version the ledger's section of `version` seals,
    /// read from the four-digit prefix of each file name the section lists.
    fn highest_sealed_in(version: &str) -> Option<i64> {
        let header = format!("version = \"{version}\"");
        let section = LEDGER.split("[[release]]").find(|section| section.contains(&header))?;
        section
            .lines()
            .filter_map(|line| line.strip_prefix("name = \""))
            .filter_map(|name| name.get(..4)?.parse::<i64>().ok())
            .max()
    }

    #[test]
    fn each_release_ends_at_the_last_migration_its_ledger_section_seals() {
        for release in RELEASES {
            assert_eq!(highest_sealed_in(ledger_version(release)), Some(release.last_migration().get()), "{release:?}");
        }
    }

    #[test]
    fn each_releases_last_branch_migration_is_the_last_embedded_one_at_or_below_its_last_migration() {
        for release in RELEASES {
            let sealed = branch_migrations()
                .iter()
                .map(|migration| MigrationVersion::new(migration.version))
                .filter(|version| *version <= release.last_migration())
                .max();
            assert_eq!(sealed, Some(release.last_branch_migration()), "{release:?}");
        }
    }
}
