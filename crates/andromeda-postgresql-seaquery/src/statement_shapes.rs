//! Statements rendered once per shape and run with the values of each run.
//!
//! The text of most statements a write runs depends on its shape alone: the
//! branch it writes, the optional parts it carries, whether a membership test
//! compares against one value or several. Its rows arrive as arrays, so the
//! text is the same for every write of that shape, and the server already
//! prepares it once per connection. Building its expression tree and rendering
//! it on every run would be work thrown away.
//!
//! [`StatementShapes`] keeps the rendered text of each shape of one statement:
//! its markers numbered, the values of the tree it binds, and which marker
//! binds which slot. A run supplies its values ([`StatementArguments`]) and the
//! shape it has; the statement is built and rendered only the first time the
//! shape is met, and every run binds its values straight into the text kept.
//!
//! The builder is a function pointer taking the shape and nothing else: it
//! cannot capture a value of the run, so the text it renders is the same for
//! every run of one shape. The shape holds the slots the values are supplied
//! in, which follow from the rest of the shape, so two runs of one shape
//! supply the same slots. A run that supplies another number of values than
//! the run that rendered its shape fails when it is run, as a value that
//! cannot be encoded does, so a shape that misses a variation of its statement
//! never binds a value to the wrong marker.
//!
//! The shapes of a statement are few (the live branch and each Snapshot
//! branch written, times the statement's own variations), and the cache holds
//! at most [`SHAPES_PER_STATEMENT`] of them, so a process that writes many
//! Snapshot branches over its life keeps only the ones it still writes.

#[cfg(any(test, feature = "test-support"))]
use crate::statement_snapshot::inlined;
use crate::{
    rendered_text::{Binding, UnnumberedSlot, bound_again},
    statement::Statement,
    statement_arguments::StatementArguments,
};
use foldhash::fast::RandomState;
use moka::sync::Cache;
use sqlx::{
    AssertSqlSafe,
    FromRow,
    Postgres,
    error::BoxDynError,
    postgres::{PgArguments, PgRow},
    query::{Query, QueryAs, QueryScalar},
};
use sqlx_core::{query::query_with_result, query_as::query_as_with_result, query_scalar::query_scalar_with_result};
use std::{
    convert::Infallible,
    hash::Hash,
    sync::{Arc, LazyLock},
};
use thiserror::Error;

/// How many shapes of one statement the cache keeps.
pub const SHAPES_PER_STATEMENT: u64 = 256;

/// The rendered text of one shape of a statement.
struct ShapedText {
    /// The text, its markers numbered `$1..`.
    sql: Arc<str>,
    /// What each marker binds, in marker order.
    bindings: Box<[Binding]>,
    /// How many values the run that rendered it supplied.
    supplied: usize,
}

/// A run supplying another number of values than the run that rendered its
/// shape.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
#[error("the statement's shape was rendered for {rendered} supplied values, and this run supplies {supplied}")]
struct MismatchedShape {
    /// How many values the run that rendered the shape supplied.
    rendered: usize,
    /// How many values this run supplies.
    supplied: usize,
}

/// The rendered texts of one statement, by shape.
pub struct StatementShapes<K> {
    /// The text of each shape met, at most [`SHAPES_PER_STATEMENT`].
    texts: LazyLock<Cache<K, Arc<ShapedText>, RandomState>>,
}

/// An empty cache of the texts of one statement.
///
/// Every run hashes its shape and compares it with the one kept, and a shape
/// carries a slot for every value its statement binds, so the shapes are
/// hashed with foldhash, a fast hasher, rather than the default `SipHash`: the
/// keys are the broker's own and need no defence against chosen collisions.
fn shape_cache<K: Hash + Eq + Send + Sync + 'static>() -> Cache<K, Arc<ShapedText>, RandomState> {
    Cache::builder().max_capacity(SHAPES_PER_STATEMENT).build_with_hasher(RandomState::default())
}

impl<K: Hash + Eq + Clone + Send + Sync + 'static> StatementShapes<K> {
    /// No shape rendered yet.
    #[must_use]
    pub const fn new() -> StatementShapes<K> {
        StatementShapes {
            texts: LazyLock::new(shape_cache::<K>),
        }
    }

    /// The statement of `shape`, run with `arguments`, the values its slots
    /// name: built by `build` and rendered when `shape` is met for the first
    /// time.
    pub fn shaped<'value, S: Statement>(&self, shape: &K, arguments: StatementArguments<'value>, build: fn(&K) -> S) -> ShapedStatement<'value> {
        let text = match self.text(shape, arguments.len(), || Ok::<S, Infallible>(build(shape))) {
            Ok(text) => text,
            Err(never) => match never {},
        };
        ShapedStatement { text, arguments }
    }

    /// The statement of `shape`, run with `arguments`, the values its slots
    /// name: built by `build` and rendered when `shape` is met for the first
    /// time.
    ///
    /// # Errors
    ///
    /// Returns what `build` returns when it cannot build the statement.
    pub fn try_shaped<'value, S: Statement, E>(
        &self,
        shape: &K,
        arguments: StatementArguments<'value>,
        build: fn(&K) -> Result<S, E>,
    ) -> Result<ShapedStatement<'value>, E> {
        let text = self.text(shape, arguments.len(), || build(shape))?;
        Ok(ShapedStatement { text, arguments })
    }

    /// The text of `shape`, rendered from what `build` builds when the shape
    /// is met for the first time, for runs supplying `supplied` values.
    fn text<S: Statement, E>(&self, shape: &K, supplied: usize, build: impl FnOnce() -> Result<S, E>) -> Result<Result<Arc<ShapedText>, UnnumberedSlot>, E> {
        if let Some(text) = self.texts.get(shape) {
            return Ok(Ok(text));
        }
        let text = ShapedText::of(&build()?, supplied).map(Arc::new);
        if let Ok(text) = &text {
            self.texts.insert(shape.clone(), Arc::clone(text));
        }
        Ok(text)
    }
}

impl<K: Hash + Eq + Clone + Send + Sync + 'static> Default for StatementShapes<K> {
    fn default() -> StatementShapes<K> {
        StatementShapes::new()
    }
}

impl ShapedText {
    /// The text `statement` renders to, for runs supplying `supplied` values.
    fn of(statement: &impl Statement, supplied: usize) -> Result<ShapedText, UnnumberedSlot> {
        let rendered = statement.rendered().finished()?;
        Ok(ShapedText {
            sql: Arc::from(rendered.sql),
            bindings: rendered.bindings.into_boxed_slice(),
            supplied,
        })
    }
}

/// One run of a statement rendered for its shape.
pub struct ShapedStatement<'value> {
    /// The rendered text of the run's shape, or why the statement built for
    /// it could not be rendered.
    text: Result<Arc<ShapedText>, UnnumberedSlot>,
    /// The values the run is supplied.
    arguments: StatementArguments<'value>,
}

impl ShapedStatement<'_> {
    /// The text of the run's shape, and its driver arguments with every slot
    /// bound from the run's values.
    fn bound(&mut self) -> (Arc<str>, Result<PgArguments, BoxDynError>) {
        match &self.text {
            Ok(text) if text.supplied == self.arguments.len() => (Arc::clone(&text.sql), bound_again(&text.bindings, &mut self.arguments)),
            Ok(text) => (
                Arc::clone(&text.sql),
                Err(MismatchedShape {
                    rendered: text.supplied,
                    supplied: self.arguments.len(),
                }
                .into()),
            ),
            Err(unnumbered) => (Arc::from(""), Err((*unnumbered).into())),
        }
    }

    /// The text of the run's shape with every value written inline, as
    /// sea-query's own inline rendering writes it; a value in an encoding of
    /// its own stays its numbered marker.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn inline_text(&self) -> String {
        let (sql, values) = self.spelled();
        inlined(&sql, &values)
    }

    /// The text of the run's shape, and the sea-query value each of its
    /// markers binds as, `None` for a value sea-query has no form for.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn spelled(&self) -> (String, Vec<Option<sea_query::Value>>) {
        match &self.text {
            Ok(text) => (
                text.sql.to_string(),
                text.bindings
                    .iter()
                    .map(|binding| match binding {
                        Binding::Value(value) => Some(value.clone()),
                        Binding::Slot(slot) | Binding::LastSlot(slot) => self.arguments.spelled(*slot),
                    })
                    .collect(),
            ),
            Err(unnumbered) => (unnumbered.to_string(), Vec::new()),
        }
    }

    /// The driver query running the statement.
    ///
    /// A value that cannot be encoded fails the query when it runs.
    pub fn into_query(mut self) -> Query<'static, Postgres, PgArguments> {
        let (sql, arguments) = self.bound();
        query_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, each row read as an `O`.
    pub fn into_query_as<O>(mut self) -> QueryAs<'static, Postgres, O, PgArguments>
    where
        O: for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.bound();
        query_as_with_result(AssertSqlSafe(sql), arguments)
    }

    /// The driver query running the statement, the first column of each row
    /// read as an `O`.
    pub fn into_query_scalar<O>(mut self) -> QueryScalar<'static, Postgres, O, PgArguments>
    where
        (O,): for<'row> FromRow<'row, PgRow>,
    {
        let (sql, arguments) = self.bound();
        query_scalar_with_result(AssertSqlSafe(sql), arguments)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        statement_arguments::StatementArguments,
        statement_shapes::{ShapedStatement, StatementShapes},
        statement_slot::Slot,
        statement_snapshot::SnapshotStatement,
    };
    use pretty_assertions::assert_eq;
    use sea_query::{Alias, Expr, ExprTrait, Query, SelectStatement, Value};
    use sqlx::Execute;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The shape of the lookup: its limit, and the slots of the identifier
    /// and the rank it compares.
    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    struct LookupShape {
        /// The rows it reads.
        limit: Limit,
        /// The identifier compared.
        id: Slot,
        /// The rank compared.
        rank: Slot,
    }

    /// Whether the lookup reads one row at most, the shape of its statement.
    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    enum Limit {
        /// Every row.
        Unlimited,
        /// One row at most.
        One,
    }

    static COUNTED: StatementShapes<LookupShape> = StatementShapes::new();

    static MISMATCHED: StatementShapes<LookupShape> = StatementShapes::new();

    static BUILT: AtomicUsize = AtomicUsize::new(0);

    /// [`lookup`], counted in [`BUILT`].
    fn counted_lookup(shape: &LookupShape) -> SelectStatement {
        BUILT.fetch_add(1, Ordering::SeqCst);
        lookup(shape)
    }

    /// `SELECT "id" FROM "entities" WHERE "id" = <id> AND "rank" > <rank>`,
    /// with `LIMIT 1` when the shape's limit says one row.
    fn lookup(shape: &LookupShape) -> SelectStatement {
        let mut select = Query::select();
        select
            .column(Alias::new("id"))
            .from(Alias::new("entities"))
            .and_where(Expr::col(Alias::new("id")).eq(shape.id.expr()))
            .and_where(Expr::col(Alias::new("rank")).gt(shape.rank.expr()));
        if shape.limit == Limit::One {
            select.limit(1);
        }
        select
    }

    fn run(limit: Limit, id: &str, rank: i64) -> ShapedStatement<'_> {
        let mut arguments = StatementArguments::default();
        let shape = LookupShape {
            limit,
            id: arguments.value(id),
            rank: arguments.value(rank),
        };
        COUNTED.shaped(&shape, arguments, counted_lookup)
    }

    #[test]
    fn a_shape_is_built_once_and_every_run_binds_its_own_values_into_its_text() {
        let first = run(Limit::Unlimited, "urn:a", 1).snapshot_parts();
        let second = run(Limit::Unlimited, "urn:b", 2).snapshot_parts();
        let limited = run(Limit::One, "urn:c", 3).snapshot_parts();
        assert_eq!(BUILT.load(Ordering::SeqCst), 2);
        assert_eq!(first.0, r#"SELECT "id" FROM "entities" WHERE "id" = $1 AND "rank" > $2"#);
        assert_eq!(second.0, first.0);
        assert_eq!(second.1, vec![Some(Value::from("urn:b")), Some(Value::BigInt(Some(2)))]);
        assert_eq!(limited.0, r#"SELECT "id" FROM "entities" WHERE "id" = $1 AND "rank" > $2 LIMIT 1"#);
    }

    #[test]
    fn a_run_supplying_another_number_of_values_than_its_shape_fails_when_run() {
        let mut rendering = StatementArguments::default();
        let rendered = LookupShape {
            limit: Limit::Unlimited,
            id: rendering.value("urn:a"),
            rank: rendering.value(1_i64),
        };
        drop(MISMATCHED.shaped(&rendered, rendering, lookup).into_query());
        let mut arguments = StatementArguments::default();
        let shape = LookupShape {
            limit: Limit::Unlimited,
            id: arguments.value("urn:b"),
            rank: arguments.value(2_i64),
        };
        arguments.value(3_i64);
        let mut query = MISMATCHED.shaped(&shape, arguments, lookup).into_query();
        let refusal = query.take_arguments().expect_err("a mismatched shape");
        assert_eq!(
            refusal.to_string(),
            "the statement's shape was rendered for 2 supplied values, and this run supplies 3"
        );
    }
}
