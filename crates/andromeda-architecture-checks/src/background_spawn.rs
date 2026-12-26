//! Background work is started by the task runtime, and by the few owners whose
//! tasks live and die with what they serve.
//!
//! A task or thread started anywhere else runs unsupervised: a panic in it goes
//! unreported, nothing restarts it, and stopping the broker does not wait for
//! it. So no production source of the broker starts one outside
//! [`SPAWN_OWNERS`], and a listed owner that starts none fails too, so the
//! list only shrinks.
//!
//! A start is a call named in [`SPAWN_NAMES`]. A path is read through the
//! source's imports, renames included, so `tokio::spawn`, `task::spawn_blocking`
//! under `use tokio::task` and `go` under `use tokio::spawn as go` are all
//! starts. A method matches by its name alone, since the syntax tree does not
//! know a receiver's type: a spawn on a task set, a task tracker, a runtime
//! handle, a thread builder or a thread scope is a start, and so is a method of
//! the broker's own, or a child process, started under the same name. The
//! tokens of a macro call, which the syntax tree leaves unparsed, are read name
//! by name, so a spawn inside `tokio::select!` is a start as well.

use crate::{
    source_imports::{Imports, TestCode},
    source_scan::{is_broker_production, workspace_sources},
    test_only::{impl_item_is_test_only, item_is_test_only},
};
use proc_macro2::{TokenStream, TokenTree};
use std::path::Path;
use syn::{
    ExprMethodCall,
    ExprPath,
    File,
    ImplItem,
    Item,
    Macro,
    visit::{Visit, visit_expr_method_call, visit_expr_path, visit_impl_item, visit_item, visit_macro},
};

/// One place allowed to start background work, and why its tasks need no
/// supervision by the task runtime.
#[derive(Clone, Copy, Debug)]
struct SpawnOwner {
    /// Workspace-relative: a package directory ending in `/`, which owns every
    /// source of the package, or one source file.
    location: &'static str,
    /// Why its tasks may run outside the task runtime.
    reason: &'static str,
}

/// The places allowed to start background work.
const SPAWN_OWNERS: &[SpawnOwner] = &[
    SpawnOwner {
        location: "crates/andromeda-task-runtime/",
        reason: "the task runtime owns background execution: it supervises, restarts and stops every task it starts",
    },
    SpawnOwner {
        location: "crates/andromeda-http-server/src/execution.rs",
        reason: "the HTTP/1 and HTTP/2 server, whose connection tasks live and die with their connection",
    },
    SpawnOwner {
        location: "crates/andromeda-http3-server/src/request_loop.rs",
        reason: "the HTTP/3 server, whose connection and request tasks live and die with their connection",
    },
    SpawnOwner {
        location: "crates/andromeda-delivery/src/mqtt/event_loop_task.rs",
        reason: "the MQTT connection event loops, each living and dying with one connection",
    },
    SpawnOwner {
        location: "crates/andromeda-http-extraction/src/blocking_decode.rs",
        reason: "the blocking request-body decoder, which puts bounded CPU work on the blocking pool for a request that awaits it",
    },
    SpawnOwner {
        location: "crates/andromeda-broker-composition/src/blocking_executor.rs",
        reason: "the blocking entity executor, which puts bounded CPU work on the blocking pool for a caller that awaits it",
    },
    SpawnOwner {
        location: "crates/andromeda-postgresql-context-store/src/entity/port/spatial_snapshot/mod.rs",
        reason: "the spatial location decode, which puts bounded CPU work on the blocking pool for a read that awaits it",
    },
    SpawnOwner {
        location: "crates/andromeda-server-tls/src/server_config_feed.rs",
        reason: "the TLS configuration feed, whose rebuild task ends when the last holder of the feed is gone",
    },
    SpawnOwner {
        location: "crates/andromeda-broker-composition/src/listeners.rs",
        reason: "the listener composition's shutdown-signal forwarder, which the composition awaits before it returns",
    },
    SpawnOwner {
        location: "crates/andromeda-postgresql-pool/",
        reason: "the PostgreSQL connection pool, whose planned-session opener holds its connection for as long as it runs, and whose opening threads run acquires that each end when their caller stops waiting",
    },
];

/// The names of the calls that start a task or a thread: the async runtime's
/// free functions and the methods of its task sets, local sets, runtime
/// handles and task builder, those of the task tracker and the pinned local
/// pool, the standard library's threads, thread builders and thread scopes,
/// and the executor extensions and the thread pool of `futures`.
const SPAWN_NAMES: &[&str] = &[
    "spawn",
    "spawn_blocking",
    "spawn_blocking_on",
    "spawn_local",
    "spawn_local_obj",
    "spawn_local_on",
    "spawn_local_with_handle",
    "spawn_obj",
    "spawn_obj_ok",
    "spawn_ok",
    "spawn_on",
    "spawn_pinned",
    "spawn_pinned_by_idx",
    "spawn_scoped",
    "spawn_with_handle",
];

/// Assert that no broker production source starts background work outside
/// [`SPAWN_OWNERS`], and that every listed owner starts some.
///
/// # Panics
///
/// Panics on a start outside the owners, on an owner that starts nothing, or
/// when a source cannot be read or parsed.
pub fn assert_background_work_has_listed_owners(workspace_root: &str) {
    let starts = workspace_sources(Path::new(workspace_root))
        .iter()
        .filter(|source| is_broker_production(&source.workspace_path))
        .flat_map(|source| source_starts(&source.workspace_path, &source.syntax))
        .collect::<Vec<_>>();
    let failures = ownership_failures(&starts, SPAWN_OWNERS);
    assert!(
        failures.is_empty(),
        "background work is started outside the task runtime and its listed owners; hand the work to the task runtime, which supervises it, or, when its tasks live and die with what they serve, list the owner with its reason:\n{}",
        failures.join("\n")
    );
}

/// One call that starts background work.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Start {
    /// Workspace-relative path of the source.
    path: String,
    /// One-based line the call's name stands on.
    line: usize,
    /// The call as it reads through the source's imports.
    call: String,
}

/// Every start outside the owners, as `path:line`, and every owner that
/// starts nothing.
fn ownership_failures(starts: &[Start], owners: &[SpawnOwner]) -> Vec<String> {
    let unowned = starts
        .iter()
        .filter(|start| !owners.iter().any(|owner| owns(owner, &start.path)))
        .map(|start| format!("{}:{} starts background work with {}", start.path, start.line, start.call));
    let idle = owners.iter().filter(|owner| !starts.iter().any(|start| owns(owner, &start.path))).map(|owner| {
        format!(
            "{} is listed as an owner ({}) and starts no background work; delete it from the owners",
            owner.location, owner.reason
        )
    });
    unowned.chain(idle).collect()
}

/// Whether `owner` covers the source at `path`.
fn owns(owner: &SpawnOwner, path: &str) -> bool {
    if owner.location.ends_with('/') {
        path.starts_with(owner.location)
    } else {
        path == owner.location
    }
}

/// Every start in the production items of the source at `path`.
fn source_starts(path: &str, syntax: &File) -> Vec<Start> {
    let imports = Imports::of(syntax, TestCode::Skipped);
    let mut finder = StartFinder {
        path,
        imports: &imports,
        starts: Vec::new(),
    };
    finder.visit_file(syntax);
    finder.starts
}

/// Finds the starts in one production source, outside test-only items.
struct StartFinder<'source> {
    /// Workspace-relative path of the source.
    path: &'source str,
    /// What the source's imports bind.
    imports: &'source Imports,
    /// The starts found.
    starts: Vec<Start>,
}

impl StartFinder<'_> {
    /// The call a path written in the source stands for, when it starts
    /// background work.
    fn started_by(&self, segments: &[String]) -> Option<String> {
        self.imports
            .readings(segments)
            .into_iter()
            .find(|reading| reading.last().is_some_and(|name| SPAWN_NAMES.contains(&name.as_str())))
            .map(|reading| reading.join("::"))
    }

    /// Record a start of `call` on `line`.
    fn record(&mut self, line: usize, call: String) {
        self.starts.push(Start {
            path: self.path.to_owned(),
            line,
            call,
        });
    }

    /// Record every name in `tokens` that starts background work.
    fn macro_tokens(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => self.macro_tokens(group.stream()),
                TokenTree::Ident(ident) => {
                    if let Some(call) = self.started_by(&[ident.to_string()]) {
                        self.record(ident.span().start().line, call);
                    }
                }
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for StartFinder<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if item_is_test_only(item) {
            return;
        }
        visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if impl_item_is_test_only(item) {
            return;
        }
        visit_impl_item(self, item);
    }

    fn visit_expr_path(&mut self, expression: &'ast ExprPath) {
        let segments = expression.path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>();
        if let (Some(call), Some(last)) = (self.started_by(&segments), expression.path.segments.last()) {
            self.record(last.ident.span().start().line, call);
        }
        visit_expr_path(self, expression);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        if SPAWN_NAMES.contains(&method.as_str()) {
            self.record(call.method.span().start().line, format!(".{method}"));
        }
        visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, invocation: &'ast Macro) {
        // clone: reading a token stream consumes it, and the syntax tree keeps its own
        self.macro_tokens(invocation.tokens.clone());
        visit_macro(self, invocation);
    }
}

#[cfg(test)]
mod tests {
    use crate::background_spawn::{SPAWN_OWNERS, SpawnOwner, Start, ownership_failures, owns, source_starts};
    use pretty_assertions::assert_eq;

    const POLICY_SOURCE: &str = "crates/andromeda-entity/src/drain.rs";

    fn starts_in(path: &str, source: &str) -> Vec<Start> {
        source_starts(path, &syn::parse_file(source).unwrap())
    }

    fn starts(source: &str) -> Vec<String> {
        starts_in(POLICY_SOURCE, source)
            .into_iter()
            .map(|start| format!("{} {}", start.line, start.call))
            .collect()
    }

    #[test]
    fn every_spelling_of_a_spawn_is_a_start() {
        for (source, call) in [
            ("fn f() { tokio::spawn(work()); }", "tokio::spawn"),
            ("fn f() { tokio::task::spawn(work()); }", "tokio::task::spawn"),
            ("use tokio::spawn as go; fn f() { go(work()); }", "tokio::spawn"),
            ("use tokio::task; fn f() { task::spawn_blocking(decode); }", "task::spawn_blocking"),
            ("use tokio::task::spawn_local; fn f() { spawn_local(work()); }", "spawn_local"),
            ("fn f() { std::thread::spawn(work); }", "std::thread::spawn"),
            ("fn f() { let start = tokio::spawn; start(work()); }", "tokio::spawn"),
            ("use std::thread; fn f() { thread::Builder::new().spawn(work); }", ".spawn"),
            ("use std::thread; fn f() { thread::scope(|scope| { scope.spawn(work); }); }", ".spawn"),
            ("fn f(set: &mut JoinSet<()>) { set.spawn(work()); }", ".spawn"),
            ("fn f(tracker: &TaskTracker) { tracker.spawn_blocking(decode); }", ".spawn_blocking"),
            ("fn f() { Handle::current().spawn(work()); }", ".spawn"),
            ("fn f(set: &mut JoinSet<()>, handle: &Handle) { set.spawn_on(work(), handle); }", ".spawn_on"),
            ("fn f() { JoinSet::spawn(&mut set, work()); }", "JoinSet::spawn"),
            ("fn f(threads: &ThreadPool) { threads.spawn_ok(work()); }", ".spawn_ok"),
            ("fn f(threads: &ThreadPool) { threads.spawn_obj_ok(work()); }", ".spawn_obj_ok"),
        ] {
            assert_eq!(starts(source), [format!("1 {call}")], "{source}");
        }
    }

    #[test]
    fn a_spawn_inside_a_macro_call_is_a_start() {
        for (source, call) in [
            ("async fn f() { tokio::select! { _ = tokio::spawn(work()) => {} } }", "spawn"),
            ("use tokio::spawn as go; async fn f() { tokio::join!(go(work())); }", "tokio::spawn"),
            ("fn f(set: &mut JoinSet<()>) { assert!(set.spawn(work()).is_finished()); }", "spawn"),
            ("macro_rules! detach { ($work:expr) => { tokio::spawn($work) }; }", "spawn"),
        ] {
            assert_eq!(starts(source), [format!("1 {call}")], "{source}");
        }
    }

    #[test]
    fn a_start_is_reported_on_the_line_of_its_call() {
        let source = "use tokio::task;\n\nfn f() {\n    let handle = work();\n    task::spawn_blocking(decode);\n}\n";
        assert_eq!(starts(source), ["5 task::spawn_blocking"]);
    }

    #[test]
    fn a_test_only_spawn_is_no_start() {
        for source in [
            "#[cfg(test)] mod tests { fn f() { tokio::spawn(work()); } }",
            "#[cfg(test)] fn f() { tokio::spawn(work()); }",
            "struct Pool; impl Pool { #[cfg(test)] fn f(&self) { tokio::spawn(work()); } }",
            "#[cfg(test)] use tokio::spawn as go; fn f() { go(work()); }",
        ] {
            assert_eq!(starts(source), [] as [String; 0], "{source}");
        }
    }

    #[test]
    fn a_call_named_otherwise_is_no_start() {
        let source = "use tokio::task::{JoinSet, yield_now}; fn f() { let set = JoinSet::new(); spawn_under(permit, job); yield_now(); handle.spawned(); }";
        assert_eq!(starts(source), [] as [String; 0]);
    }

    #[test]
    fn a_start_in_a_policy_crate_the_composition_or_tenancy_fails_with_its_location() {
        for path in [
            POLICY_SOURCE,
            "crates/andromeda-broker-composition/src/event/queued_handoff.rs",
            "crates/andromeda-tenancy/src/runtime/teardown.rs",
        ] {
            let failures = ownership_failures(&starts_in(path, "fn f() {\n    tokio::spawn(work());\n}"), SPAWN_OWNERS);
            assert!(failures.contains(&format!("{path}:2 starts background work with tokio::spawn")), "{failures:?}");
        }
    }

    #[test]
    fn a_policy_crate_spawning_through_a_renamed_import_or_on_a_task_set_fails() {
        for (source, call) in [
            ("use tokio::spawn as detach; fn f() { detach(work()); }", "tokio::spawn"),
            ("fn f(set: &mut JoinSet<()>) { set.spawn(work()); }", ".spawn"),
        ] {
            let failures = ownership_failures(&starts_in(POLICY_SOURCE, source), SPAWN_OWNERS);
            assert!(
                failures.contains(&format!("{POLICY_SOURCE}:1 starts background work with {call}")),
                "{failures:?}"
            );
        }
    }

    #[test]
    fn a_start_by_a_listed_owner_passes() {
        let owners = [SpawnOwner {
            location: "crates/andromeda-task-runtime/",
            reason: "owns background execution",
        }];
        let starts = starts_in("crates/andromeda-task-runtime/src/supervisor.rs", "fn f() { tokio::spawn(work()); }");
        assert_eq!(ownership_failures(&starts, &owners), [] as [String; 0]);
    }

    #[test]
    fn a_listed_owner_that_starts_nothing_fails() {
        let owners = [SpawnOwner {
            location: "crates/andromeda-server-tls/src/server_config_feed.rs",
            reason: "the TLS configuration feed",
        }];
        assert_eq!(
            ownership_failures(&[], &owners),
            [
                "crates/andromeda-server-tls/src/server_config_feed.rs is listed as an owner (the TLS configuration feed) and starts no background work; delete it from the owners"
            ]
        );
    }

    #[test]
    fn a_package_owner_covers_its_whole_package_and_a_file_owner_its_one_file() {
        let package = SpawnOwner {
            location: "crates/andromeda-task-runtime/",
            reason: "owns background execution",
        };
        let file = SpawnOwner {
            location: "crates/andromeda-broker-composition/src/listeners.rs",
            reason: "the shutdown-signal forwarder",
        };
        assert!(owns(&package, "crates/andromeda-task-runtime/src/keyed_slots.rs"));
        assert!(!owns(&package, "crates/andromeda-task-runtime-extra/src/lib.rs"));
        assert!(owns(&file, "crates/andromeda-broker-composition/src/listeners.rs"));
        assert!(!owns(&file, "crates/andromeda-broker-composition/src/listeners/serving.rs"));
    }
}
