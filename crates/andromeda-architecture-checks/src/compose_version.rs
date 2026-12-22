//! The published Compose file runs the broker of the version the workspace
//! builds.
//!
//! A release attaches the Compose file of its tag, and whoever downloads it
//! gets the broker its image tag names. The tag spells the workspace version a
//! second time, so a release that moves only one of them ships a file that
//! starts another release's broker. The gate holds the two together.

use crate::workspace_file::{read_toml_document, read_workspace_file};
use std::path::Path;
use toml_edit::DocumentMut;

/// The Compose file a release attaches, relative to the workspace root.
const COMPOSE_FILE: &str = "docker/compose/docker-compose.yaml";

/// The manifest that holds the workspace version, relative to the workspace
/// root.
const ROOT_MANIFEST: &str = "Cargo.toml";

/// The key a Compose service names its image under.
const IMAGE_KEY: &str = "image:";

/// The end of the broker image's repository, whoever owns the registry
/// namespace it is published in.
const BROKER_REPOSITORY: &str = "/andromeda";

/// Assert that every broker service of the published Compose file runs the
/// image tagged with the version `[workspace.package]` sets.
///
/// # Panics
///
/// Panics when a broker image carries another tag or none, when the file runs
/// no broker image the gate can find, when `Cargo.toml` sets no workspace
/// version, or when either file cannot be read.
pub fn assert_the_compose_file_runs_the_workspace_version(workspace_root: &str) {
    let root = Path::new(workspace_root);
    let mut violations = Vec::new();
    let manifest = read_toml_document(root, ROOT_MANIFEST, &mut violations);
    let compose = read_workspace_file(root, COMPOSE_FILE, &mut violations);
    if let (Some(manifest), Some(compose)) = (manifest, compose) {
        match workspace_version(&manifest) {
            Some(version) => violations.extend(other_versions(&compose, version)),
            None => violations.push(format!("{ROOT_MANIFEST} sets no workspace.package.version")),
        }
    }
    assert!(
        violations.is_empty(),
        "a Compose file that doesn't run the workspace version:\n{}",
        violations.join("\n")
    );
}

/// The version `[workspace.package]` of `manifest` sets.
fn workspace_version(manifest: &DocumentMut) -> Option<&str> {
    manifest.get("workspace")?.get("package")?.get("version")?.as_str()
}

/// One finding per broker image in `compose` that isn't tagged `version`, or
/// the one finding that it runs none.
fn other_versions(compose: &str, version: &str) -> Vec<String> {
    let images: Vec<&str> = broker_images(compose).collect();
    if images.is_empty() {
        return vec![format!(
            "{COMPOSE_FILE} runs no image of a repository ending in `{BROKER_REPOSITORY}`, so nothing shows which broker it starts"
        )];
    }
    images
        .into_iter()
        .filter(|image| repository_and_tag(image).1 != Some(version))
        .map(|image| format!("{COMPOSE_FILE} runs {image}, but {ROOT_MANIFEST} sets the workspace version {version}"))
        .collect()
}

/// The reference of every broker image a service in `compose` runs.
fn broker_images(compose: &str) -> impl Iterator<Item = &str> {
    compose
        .lines()
        .filter_map(|line| line.trim().strip_prefix(IMAGE_KEY))
        .filter_map(|value| value.split_whitespace().next())
        .map(|image| image.trim_matches(['"', '\'']))
        .filter(|image| repository_and_tag(image).0.ends_with(BROKER_REPOSITORY))
}

/// The repository of an image reference and its tag, without the digest. A
/// colon ahead of the last `/` belongs to the registry's port.
fn repository_and_tag(image: &str) -> (&str, Option<&str>) {
    let name = image.split_once('@').map_or(image, |(name, _)| name);
    match name.rsplit_once(':') {
        Some((repository, tag)) if !tag.contains('/') => (repository, Some(tag)),
        Some(_) | None => (name, None),
    }
}

#[cfg(test)]
mod tests {
    use crate::compose_version::{assert_the_compose_file_runs_the_workspace_version, other_versions, repository_and_tag};
    use pretty_assertions::assert_eq;
    use std::{env, fs, process};

    /// A workspace at version `version` whose Compose file runs the broker
    /// image tagged `tag`.
    fn scratch_workspace(name: &str, version: &str, tag: &str) -> String {
        let root = env::temp_dir().join(format!("andromeda-compose-version-{}-{name}", process::id()));
        let compose = root.join("docker/compose");
        fs::create_dir_all(&compose).unwrap();
        fs::write(root.join("Cargo.toml"), format!("[workspace.package]\nversion = \"{version}\"\n")).unwrap();
        fs::write(
            compose.join("docker-compose.yaml"),
            compose_file(&format!("registry.example/owner/andromeda:{tag}")),
        )
        .unwrap();
        root.to_string_lossy().into_owned()
    }

    fn compose_file(broker: &str) -> String {
        format!("services:\n  postgresql:\n    image: registry.example/owner/postgresql:18.7\n  andromeda:\n    image: {broker}\n")
    }

    #[test]
    fn a_compose_file_running_the_workspace_version_passes() {
        assert_the_compose_file_runs_the_workspace_version(&scratch_workspace("agree", "1.2.0", "1.2.0"));
    }

    #[test]
    #[should_panic(
        expected = "docker/compose/docker-compose.yaml runs registry.example/owner/andromeda:1.1.1, but Cargo.toml sets the workspace version 1.2.0"
    )]
    fn a_compose_file_running_another_version_fails() {
        assert_the_compose_file_runs_the_workspace_version(&scratch_workspace("disagree", "1.2.0", "1.1.1"));
    }

    #[test]
    #[should_panic(expected = "docker/compose/docker-compose.yaml could not be read")]
    fn a_workspace_without_the_compose_file_fails() {
        let root = env::temp_dir().join(format!("andromeda-compose-version-{}-absent", process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace.package]\nversion = \"1.2.0\"\n").unwrap();
        assert_the_compose_file_runs_the_workspace_version(&root.to_string_lossy());
    }

    #[test]
    #[should_panic(expected = "Cargo.toml sets no workspace.package.version")]
    fn a_manifest_without_a_workspace_version_fails() {
        let root = scratch_workspace("unversioned", "1.2.0", "1.2.0");
        fs::write(format!("{root}/Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        assert_the_compose_file_runs_the_workspace_version(&root);
    }

    #[test]
    fn a_quoted_or_digest_pinned_image_of_the_version_passes() {
        for broker in [
            "\"registry.example/owner/andromeda:1.2.0\"",
            "registry.example/owner/andromeda:1.2.0@sha256:0123",
            "registry.example:5000/owner/andromeda:1.2.0 # the broker",
        ] {
            assert_eq!(other_versions(&compose_file(broker), "1.2.0"), Vec::<String>::new(), "{broker}");
        }
    }

    #[test]
    fn a_floating_or_missing_tag_is_a_finding() {
        for broker in [
            "registry.example/owner/andromeda:latest",
            "registry.example/owner/andromeda:1.2",
            "registry.example:5000/owner/andromeda",
        ] {
            assert_eq!(
                other_versions(&compose_file(broker), "1.2.0"),
                [format!(
                    "docker/compose/docker-compose.yaml runs {broker}, but Cargo.toml sets the workspace version 1.2.0"
                )]
            );
        }
    }

    #[test]
    fn a_compose_file_without_a_broker_image_is_a_finding() {
        for broker in ["registry.example/owner/andromeda-ci:1.2.0", "registry.example/owner/postgresql:1.2.0"] {
            assert_eq!(other_versions(&compose_file(broker), "1.2.0").len(), 1, "{broker}");
        }
    }

    #[test]
    fn a_registry_port_is_no_tag() {
        assert_eq!(
            repository_and_tag("registry.example:5000/owner/andromeda"),
            ("registry.example:5000/owner/andromeda", None)
        );
    }
}
