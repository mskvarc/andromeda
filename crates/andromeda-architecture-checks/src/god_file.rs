//! The workspace-wide ceiling on production file length.
//!
//! No production file passes 400 lines. A file over that signal line fails
//! unless it is on a baseline that can only shrink: a baseline file that falls
//! back under the line must be removed. A file over the 600-line hard limit
//! fails even on the baseline. A file's production lines are every line outside
//! its test-only code, wherever that code sits in the file. Integration tests,
//! `*tests.rs` files, package build scripts and modules declared test-only are
//! not production and are not counted.

mod production_lines;

use crate::{
    god_file::production_lines::production_line_count,
    source_scan::{is_build_script, workspace_sources},
};
use std::{collections::BTreeSet, path::Path};

/// The hard limit: a production source past this many lines fails outright.
pub const GOD_FILE_HARD_LIMIT: usize = 600;

/// The signal line: a production source past this is a split signal, tolerated
/// only while it is on the shrinking baseline.
pub const GOD_FILE_SIGNAL_LIMIT: usize = 400;

/// The production files between the signal line and the hard limit when the gate
/// was introduced.
///
/// Each entry is a file the project has yet to split. A new file over the signal
/// line fails the gate immediately; a file split back under the line must be
/// removed from this list, which a stale-entry check enforces, so the baseline
/// can only shrink toward empty.
pub const GOD_FILE_BASELINE: &[&str] = &[];

/// Assert that no production file exceeds the hard limit, and that the set of
/// files over the signal line has only shrunk from the baseline.
///
/// # Panics
///
/// Panics on a file over the hard limit, on a new file over the signal line, on
/// a baseline file that has fallen back under the signal line, or when a
/// source cannot be read or does not parse as Rust.
pub fn assert_no_god_files(workspace_root: &str, baseline: &[&str]) {
    let baseline: BTreeSet<&str> = baseline.iter().copied().collect();

    let mut over_hard = Vec::new();
    let mut new_over_signal = Vec::new();
    let mut over_signal_paths = BTreeSet::new();

    for source in workspace_sources(Path::new(workspace_root)) {
        if !is_measured(&source.workspace_path) {
            continue;
        }
        let lines = production_line_count(&source.syntax, &source.text);
        let path = source.workspace_path;
        if lines > GOD_FILE_HARD_LIMIT {
            over_hard.push(format!("{path}: {lines} production lines"));
            over_signal_paths.insert(path);
        } else if lines > GOD_FILE_SIGNAL_LIMIT {
            if !baseline.contains(path.as_str()) {
                new_over_signal.push(format!("{path}: {lines} production lines"));
            }
            over_signal_paths.insert(path);
        }
    }
    over_hard.sort();
    new_over_signal.sort();

    let stale: Vec<&str> = baseline.iter().copied().filter(|path| !over_signal_paths.contains(*path)).collect();

    assert!(
        over_hard.is_empty(),
        "these files exceed the {GOD_FILE_HARD_LIMIT}-line hard limit and must be split:\n{}",
        over_hard.join("\n")
    );
    assert!(
        new_over_signal.is_empty(),
        "these files crossed the {GOD_FILE_SIGNAL_LIMIT}-line signal without being on the baseline; split them (the baseline only shrinks):\n{}",
        new_over_signal.join("\n")
    );
    assert!(
        stale.is_empty(),
        "these baseline files are back under the {GOD_FILE_SIGNAL_LIMIT}-line signal; delete them from the baseline:\n{}",
        stale.join("\n")
    );
}

/// Whether the length rule measures the source at a workspace-relative path.
///
/// Integration tests under `tests/`, `*tests.rs` files and package build
/// scripts are not production code. The black-box suite's library is held to
/// the rule like any other package.
fn is_measured(workspace_path: &str) -> bool {
    !workspace_path.contains("/tests/") && !is_build_script(workspace_path) && !workspace_path.ends_with("tests.rs")
}

#[cfg(test)]
mod tests {
    use crate::god_file::assert_no_god_files;
    use std::{env, fs, process};

    /// One production line, repeatable within a file.
    const PRODUCTION_LINE: &str = "const _: () = ();\n";

    /// A scratch workspace holding one source with `text` at `relative`.
    fn scratch_workspace(name: &str, relative: &str, text: &str) -> String {
        let root = env::temp_dir().join(format!("andromeda-god-file-{}-{name}", process::id()));
        let path = root.join(relative);
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).unwrap_or_else(|error| panic!("{error}"));
        }
        fs::write(&path, text).unwrap_or_else(|error| panic!("{error}"));
        root.to_string_lossy().into_owned()
    }

    #[test]
    #[should_panic(expected = "crates/fixture/src/ewkb_build.rs: 401 production lines")]
    fn a_module_named_ewkb_build_past_the_signal_line_fails() {
        assert_no_god_files(
            &scratch_workspace("ewkb-build", "crates/fixture/src/ewkb_build.rs", &PRODUCTION_LINE.repeat(401)),
            &[],
        );
    }

    #[test]
    #[should_panic(expected = "crates/fixture/src/rowstore_rebuild.rs: 401 production lines")]
    fn a_module_named_rowstore_rebuild_past_the_signal_line_fails() {
        assert_no_god_files(
            &scratch_workspace("rowstore-rebuild", "crates/fixture/src/rowstore_rebuild.rs", &PRODUCTION_LINE.repeat(401)),
            &[],
        );
    }

    #[test]
    fn a_package_build_script_past_the_signal_line_is_not_measured() {
        assert_no_god_files(&scratch_workspace("build-script", "crates/fixture/build.rs", &PRODUCTION_LINE.repeat(401)), &[]);
    }

    #[test]
    #[should_panic(expected = "crates/fixture/src/lib.rs: 410 production lines")]
    fn production_lines_below_a_test_module_declared_on_line_ten_are_counted() {
        let text = format!("{}#[cfg(test)] mod tests;\n{}", PRODUCTION_LINE.repeat(9), PRODUCTION_LINE.repeat(401));
        assert_no_god_files(&scratch_workspace("declared-test-module", "crates/fixture/src/lib.rs", &text), &[]);
    }

    #[test]
    fn a_file_past_the_signal_line_only_with_its_closing_test_module_passes() {
        let text = format!("{}#[cfg(test)]\nmod tests {{\n{}}}\n", PRODUCTION_LINE.repeat(400), PRODUCTION_LINE.repeat(400));
        assert_no_god_files(&scratch_workspace("closing-test-module", "crates/fixture/src/lib.rs", &text), &[]);
    }
}
