//! The PostgreSQL system catalog relations the broker and its test harness
//! read, named for sea-query.

use sea_query::Iden;

/// The `information_schema` schema.
#[derive(Iden, Clone, Copy)]
#[iden = "information_schema"]
pub struct InformationSchema;

/// `information_schema.columns`: one row per column of every relation.
#[derive(Iden, Clone, Copy)]
pub enum InformationSchemaColumns {
    /// The relation itself.
    #[iden = "columns"]
    Table,
    /// The schema of the column's relation.
    TableSchema,
    /// The column's relation.
    TableName,
    /// The column's name.
    ColumnName,
    /// How an identity column generates its value, NULL for any other column.
    IdentityGeneration,
    /// `ALWAYS` for a stored generated column, `NEVER` otherwise.
    IsGenerated,
    /// The column's 1-based position in its relation.
    OrdinalPosition,
}

/// `information_schema.tables`: one row per table and view.
#[derive(Iden, Clone, Copy)]
pub enum InformationSchemaTables {
    /// The relation itself.
    #[iden = "tables"]
    Table,
    /// The schema of the relation.
    TableSchema,
    /// The relation's name.
    TableName,
}

/// `information_schema.views`: one row per view.
#[derive(Iden, Clone, Copy)]
pub enum InformationSchemaViews {
    /// The relation itself.
    #[iden = "views"]
    Table,
    /// The schema of the view.
    TableSchema,
    /// The view's name.
    TableName,
}

/// `pg_class`: one row per relation.
#[derive(Iden, Clone, Copy)]
pub enum PgClass {
    /// The relation itself.
    #[iden = "pg_class"]
    Table,
    /// The relation's OID.
    Oid,
    /// The relation's name.
    Relname,
    /// The OID of the relation's schema.
    Relnamespace,
    /// The relation's kind: `r` for an ordinary table.
    Relkind,
}

/// `pg_constraint`: one row per table constraint.
#[derive(Iden, Clone, Copy)]
pub enum PgConstraint {
    /// The relation itself.
    #[iden = "pg_constraint"]
    Table,
    /// The OID of the relation the constraint is declared on.
    Conrelid,
    /// The OID of the relation a foreign key references.
    Confrelid,
    /// The constraint's kind: `f` for a foreign key.
    Contype,
}

/// `pg_namespace`: one row per schema.
#[derive(Iden, Clone, Copy)]
pub enum PgNamespace {
    /// The relation itself.
    #[iden = "pg_namespace"]
    Table,
    /// The schema's OID.
    Oid,
    /// The schema's name.
    Nspname,
}

/// `pg_database`: one row per database of the server.
#[derive(Iden, Clone, Copy)]
pub enum PgDatabase {
    /// The relation itself.
    #[iden = "pg_database"]
    Table,
    /// The database's name.
    Datname,
    /// Whether any role allowed to create databases may copy it.
    Datistemplate,
    /// Whether sessions may connect to it.
    Datallowconn,
    /// The most sessions it admits at once, `-1` for no limit, or
    /// [`INVALID_DATABASE_CONNECTION_LIMIT`] while it is invalid.
    Datconnlimit,
}

/// The `pg_database.datconnlimit` of a database a `DROP DATABASE` began
/// removing and never finished, as an interrupted drop or a server restart
/// during one leaves it. PostgreSQL refuses every connection to such a
/// database and lets only another `DROP DATABASE` act on it.
pub const INVALID_DATABASE_CONNECTION_LIMIT: i32 = -2;

/// `pg_stat_activity`: one row per server process.
#[derive(Iden, Clone, Copy)]
pub enum PgStatActivity {
    /// The relation itself.
    #[iden = "pg_stat_activity"]
    Table,
    /// The process's kind: `client backend` for a client session.
    BackendType,
    /// The `application_name` the session set.
    ApplicationName,
    /// The database the session is connected to.
    Datname,
    /// The process id of the session's backend.
    Pid,
    /// The start of the session's current transaction, NULL while it is in
    /// none.
    XactStart,
    /// The kind of event the session waits for, `Lock` while it waits on a
    /// heavyweight lock, NULL while it waits for nothing.
    WaitEventType,
    /// What the session is doing: `active` while it runs a statement.
    State,
    /// The text of the session's current statement, or of its last one while
    /// it runs none.
    Query,
}

/// `pg_stat_user_tables`: one row per user table of the current database,
/// with its cumulative statistics.
#[derive(Iden, Clone, Copy)]
pub enum PgStatUserTables {
    /// The relation itself.
    #[iden = "pg_stat_user_tables"]
    Table,
    /// The schema holding the table.
    Schemaname,
    /// The table's name.
    Relname,
    /// The estimated live rows.
    NLiveTup,
    /// The estimated dead rows, those no vacuum has removed yet.
    NDeadTup,
    /// The rows inserted since the statistics were last reset.
    NTupIns,
    /// The rows updated since the statistics were last reset, heap-only
    /// updates included.
    NTupUpd,
    /// The heap-only updates among `n_tup_upd`: those that wrote no index
    /// entry.
    NTupHotUpd,
}
