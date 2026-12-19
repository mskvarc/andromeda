use crate::trait_capability::{RefusedHolder, assert_traits_are_held_for_one_capability, refused_among};
use pretty_assertions::assert_eq;
use std::{env, fs, process};

/// A refused holder as [`refused`] gives it: its baseline key and the methods it calls.
type Refused = (String, Vec<String>);

/// Method names for fixture traits, the first `count` of them taken.
const METHODS: [&str; 10] = ["open", "close", "post", "void", "audit", "export", "import", "archive", "balance", "reconcile"];

/// A trait named `name` declaring the first `count` of [`METHODS`], each taking `&self`.
fn declared(name: &str, count: usize) -> String {
    let methods = METHODS[..count].iter().map(|method| ["fn ", method, "(&self);"].concat()).collect::<String>();
    format!("pub trait {name} {{ {methods} }}")
}

/// The refused holders among `sources`, each a workspace-relative path and its
/// text, as their baseline keys and the methods each calls, ordered by key.
fn refused(sources: &[(&str, &str)]) -> Vec<Refused> {
    let parsed = sources.iter().map(|(path, text)| (*path, syn::parse_file(text).unwrap())).collect::<Vec<_>>();
    let borrowed = parsed.iter().map(|(path, syntax)| (*path, syntax)).collect::<Vec<_>>();
    let mut found = refused_among(&borrowed)
        .into_iter()
        .map(|holder| (holder.key(), holder.called))
        .collect::<Vec<_>>();
    found.sort();
    found
}

/// The refused holders of a fixture declaring the trait `Ledger` with `count`
/// methods beside `holders`.
fn refused_with_ledger(count: usize, holders: &str) -> Vec<Refused> {
    refused(&[
        ("crates/ledger/src/ledger.rs", &declared("Ledger", count)),
        ("crates/ledger/src/holders.rs", holders),
    ])
}

/// A key and its called methods, as [`refused`] gives them.
fn entry(key: &str, called: &[&str]) -> Refused {
    (key.to_owned(), called.iter().map(|method| (*method).to_owned()).collect())
}

#[test]
fn a_trait_of_eight_methods_whose_only_holder_calls_two_is_refused() {
    let holders = "pub struct Clerk { ledger: Arc<dyn Ledger> }\nimpl Clerk { fn settle(&self) { self.ledger.open(); self.ledger.post(); } }";
    let parsed = [
        ("crates/ledger/src/ledger.rs", declared("Ledger", 8)),
        ("crates/ledger/src/clerk.rs", holders.to_owned()),
    ]
    .map(|(path, text)| (path, syn::parse_file(&text).unwrap()));
    let borrowed = parsed.iter().map(|(path, syntax)| (*path, syntax)).collect::<Vec<_>>();
    let reports = refused_among(&borrowed).iter().map(RefusedHolder::report).collect::<Vec<_>>();
    assert_eq!(
        reports,
        ["crates/ledger/src/clerk.rs:1: Clerk.ledger holds Ledger (8 methods) and calls 2: open, post"]
    );
}

#[test]
fn a_port_whose_service_calls_every_method_passes_beside_holders_that_pass_it_on() {
    let holders = "pub struct Ports { pub ledger: Arc<dyn Ledger> }
        pub struct Service { ledger: Arc<dyn Ledger> }
        impl Service {
            pub fn new(ledger: Arc<dyn Ledger>) -> Service { Service { ledger } }
            fn book(&self) { self.ledger.open(); self.ledger.close(); self.ledger.post(); self.ledger.void(); }
        }
        impl Drop for Service {
            fn drop(&mut self) { self.ledger.audit(); self.ledger.export(); self.ledger.import(); self.ledger.archive(); }
        }";
    assert_eq!(refused_with_ledger(8, holders), Vec::<Refused>::new());
}

#[test]
fn a_holder_that_calls_half_the_methods_passes_and_one_that_calls_fewer_is_refused() {
    let holders = "pub struct Half { ledger: Arc<dyn Ledger> }
        impl Half { fn work(&self) { self.ledger.open(); self.ledger.close(); self.ledger.post(); self.ledger.void(); } }
        pub struct Fewer { ledger: Arc<dyn Ledger> }
        impl Fewer { fn work(&self) { self.ledger.open(); self.ledger.close(); self.ledger.post(); } }";
    assert_eq!(
        refused_with_ledger(8, holders),
        [entry("crates/ledger/src/holders.rs: Fewer.ledger: Ledger", &["close", "open", "post"])]
    );
}

#[test]
fn a_holder_that_calls_no_method_is_not_measured() {
    let holders = "pub struct Bundle { ledger: Arc<dyn Ledger> }
        impl Bundle { fn ledger(&self) -> Arc<dyn Ledger> { Arc::clone(&self.ledger) } }
        fn hand_on(ledger: &dyn Ledger) -> usize { record(ledger) }";
    assert_eq!(refused_with_ledger(8, holders), Vec::<Refused>::new());
}

#[test]
fn a_trait_of_five_methods_is_not_measured() {
    let holders = "fn open_only(ledger: &dyn Ledger) { ledger.open(); }";
    assert_eq!(refused_with_ledger(5, holders), Vec::<Refused>::new());
}

#[test]
fn an_associated_function_without_a_receiver_is_not_a_method() {
    let ledger = "pub trait Ledger { fn new() -> Self; fn open(&self); fn close(&self); fn post(&self); fn void(&self); fn audit(&self); }";
    let holders = "fn open_only(ledger: &dyn Ledger) { ledger.open(); }";
    assert_eq!(
        refused(&[("crates/ledger/src/ledger.rs", ledger), ("crates/ledger/src/holders.rs", holders)]),
        Vec::<Refused>::new()
    );
}

#[test]
fn parameters_hold_the_trait_as_an_object_as_impl_and_as_a_bounded_type_parameter() {
    let holders = "fn by_reference(ledger: &dyn Ledger) { ledger.open(); }
        fn boxed(ledger: Box<dyn Ledger + Send>) { ledger.open(); }
        fn implemented(ledger: impl Ledger) { ledger.open(); }
        fn bounded<L: Ledger>(ledger: &L) { ledger.open(); }
        fn constrained<L>(ledger: Rc<L>) where L: Ledger { ledger.open(); }
        pub struct Desk<L: Ledger> { ledger: L }
        impl<L: Ledger> Desk<L> { fn check(&self, other: &L) { other.close(); self.ledger.open(); } }";
    assert_eq!(
        refused_with_ledger(8, holders),
        [
            entry("crates/ledger/src/holders.rs: Desk.ledger: Ledger", &["open"]),
            entry("crates/ledger/src/holders.rs: Desk::check(other): Ledger", &["close"]),
            entry("crates/ledger/src/holders.rs: bounded(ledger): Ledger", &["open"]),
            entry("crates/ledger/src/holders.rs: boxed(ledger): Ledger", &["open"]),
            entry("crates/ledger/src/holders.rs: by_reference(ledger): Ledger", &["open"]),
            entry("crates/ledger/src/holders.rs: constrained(ledger): Ledger", &["open"]),
            entry("crates/ledger/src/holders.rs: implemented(ledger): Ledger", &["open"]),
        ]
    );
}

#[test]
fn a_trait_reached_through_another_container_is_not_held() {
    let holders = "pub struct Clerks { ledgers: Vec<Arc<dyn Ledger>>, spare: Option<Arc<dyn Ledger>> }
        impl Clerks { fn first(&self) { self.ledgers[0].open(); } }";
    assert_eq!(refused_with_ledger(8, holders), Vec::<Refused>::new());
}

#[test]
fn calls_through_locals_bound_to_a_field_are_the_field_s_calls() {
    let holders = "pub struct Clerk { ledger: Arc<dyn Ledger> }
        impl Clerk {
            fn run(&self) {
                let shared = Arc::clone(&self.ledger);
                let borrowed = &self.ledger;
                let Self { ledger: taken, .. } = self;
                spawn(async move { shared.open(); });
                borrowed.close();
                taken.post();
                self.ledger.as_ref().void();
            }
        }";
    assert_eq!(
        refused_with_ledger(10, holders),
        [entry("crates/ledger/src/holders.rs: Clerk.ledger: Ledger", &["close", "open", "post", "void"])]
    );
}

#[test]
fn calls_through_a_local_bound_to_a_parameter_are_the_parameter_s_calls() {
    let holders = "fn settle(ledger: &dyn Ledger) { let same = ledger; same.open(); (*ledger).close(); }";
    assert_eq!(
        refused_with_ledger(8, holders),
        [entry("crates/ledger/src/holders.rs: settle(ledger): Ledger", &["close", "open"])]
    );
}

#[test]
fn a_method_of_the_same_name_on_another_value_is_not_counted() {
    let holders = "pub struct Clerk { ledger: Arc<dyn Ledger>, door: Door }
        impl Clerk { fn run(&self) { self.ledger.open(); self.door.close(); self.door.post(); self.door.void(); } }";
    assert_eq!(
        refused_with_ledger(8, holders),
        [entry("crates/ledger/src/holders.rs: Clerk.ledger: Ledger", &["open"])]
    );
}

#[test]
fn a_struct_of_the_same_name_in_another_package_is_read_apart() {
    let first = "pub struct Clerk { ledger: Arc<dyn Ledger> }\nimpl Clerk { fn run(&self) { self.ledger.open(); } }";
    let second = "pub struct Clerk { ledger: Arc<dyn Ledger> }
        impl Clerk { fn run(&self) { self.ledger.open(); self.ledger.close(); self.ledger.post(); self.ledger.void(); } }";
    let found = refused(&[
        ("crates/ledger/src/ledger.rs", &declared("Ledger", 8)),
        ("crates/first/src/clerk.rs", first),
        ("crates/second/src/clerk.rs", second),
    ]);
    assert_eq!(found, [entry("crates/first/src/clerk.rs: Clerk.ledger: Ledger", &["open"])]);
}

#[test]
fn test_only_holders_and_calls_are_not_read() {
    let holders = "#[cfg(test)]
        mod tests { pub struct Double { ledger: Arc<dyn Ledger> } impl Double { fn run(&self) { self.ledger.open(); } } }
        pub struct Clerk { ledger: Arc<dyn Ledger>, #[cfg(test)] probe: Arc<dyn Ledger> }
        impl Clerk {
            fn run(&self) { self.ledger.open(); self.ledger.close(); self.ledger.post(); }
            #[cfg(test)]
            fn only_in_tests(&self) { self.ledger.void(); self.probe.open(); }
        }
        #[cfg(test)]
        fn probe(ledger: &dyn Ledger) { ledger.open(); }";
    assert_eq!(
        refused_with_ledger(8, holders),
        [entry("crates/ledger/src/holders.rs: Clerk.ledger: Ledger", &["close", "open", "post"])]
    );
}

/// A scratch workspace holding the eight-method trait `Ledger` and the holder
/// `Clerk.ledger`, which calls two of its methods.
fn scratch_workspace(name: &str) -> String {
    let root = env::temp_dir().join(format!("andromeda-trait-capability-{}-{name}", process::id()));
    let package = root.join("crates/ledger/src");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("ledger.rs"), declared("Ledger", 8)).unwrap();
    let clerk = "pub struct Clerk { ledger: Arc<dyn Ledger> }\nimpl Clerk { fn settle(&self) { self.ledger.open(); self.ledger.post(); } }\n";
    fs::write(package.join("clerk.rs"), clerk).unwrap();
    root.to_string_lossy().into_owned()
}

#[test]
#[should_panic(expected = "crates/ledger/src/clerk.rs:1: Clerk.ledger holds Ledger (8 methods) and calls 2: open, post")]
fn a_holder_below_half_of_its_trait_fails_the_gate() {
    assert_traits_are_held_for_one_capability(&scratch_workspace("refused"), &[]);
}

#[test]
fn a_refused_holder_on_the_baseline_passes_the_gate() {
    assert_traits_are_held_for_one_capability(&scratch_workspace("baseline"), &["crates/ledger/src/clerk.rs: Clerk.ledger: Ledger"]);
}

#[test]
#[should_panic(expected = "delete them from the baseline:\ncrates/ledger/src/desk.rs: Desk.ledger: Ledger")]
fn a_baseline_entry_no_holder_is_refused_for_fails_the_gate() {
    assert_traits_are_held_for_one_capability(
        &scratch_workspace("stale"),
        &[
            "crates/ledger/src/clerk.rs: Clerk.ledger: Ledger",
            "crates/ledger/src/desk.rs: Desk.ledger: Ledger",
        ],
    );
}
