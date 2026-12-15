//! How long one write takes to lock and release its entity's identifier while
//! other writes hold theirs.
//!
//! Every update of an existing entity locks its identifier before it takes a
//! pool connection, and every chunk of a batch locks the identifiers of all its
//! entities. These measure locking and releasing one identifier nobody holds
//! while no other identifier, a thousand or a hundred thousand are held. Thirty
//! two batches of 2,048 entities in flight hold about 65,000.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::id_lock::IdLocks;
use andromeda_ngsi_ld_lexicon::identifier::{Identifier, IdentifierParseError};
use criterion::{BenchmarkId, Criterion};
use futures::executor::block_on;
use std::hint::black_box;

/// Why the benchmark could not be set up.
#[derive(Debug, thiserror::Error)]
enum SetupError {
    /// An identifier of the benchmark does not parse.
    #[error("an identifier does not parse")]
    Identifier(#[from] IdentifierParseError),
}

/// The identifier of the `index`th vehicle.
fn vehicle(index: usize) -> Result<Identifier, IdentifierParseError> {
    format!("urn:ngsi-ld:Vehicle:{index}").parse()
}

/// Lock and release one identifier beside each number of held locks.
fn bench_one_lock(criterion: &mut Criterion) -> Result<(), SetupError> {
    let probe: Identifier = "urn:ngsi-ld:Vehicle:probe".parse()?;
    let mut group = criterion.benchmark_group("id_locks");
    for held in [0, 1_000, 100_000] {
        let locks = IdLocks::default();
        let ids = (0..held).map(vehicle).collect::<Result<Vec<Identifier>, IdentifierParseError>>()?;
        let guards = block_on(locks.lock_all(&ContextTarget::Live, ids.iter().collect()));
        group.bench_with_input(BenchmarkId::new("lock_one", held), &probe, |bencher, probe| {
            bencher.iter(|| drop(block_on(locks.lock(&ContextTarget::Live, black_box(probe)))));
        });
        drop(guards);
    }
    group.finish();
    Ok(())
}

/// Run every benchmark, or fail with the reason it cannot be set up.
fn main() -> Result<(), SetupError> {
    let mut criterion = Criterion::default().configure_from_args();
    bench_one_lock(&mut criterion)?;
    criterion.final_summary();
    Ok(())
}
