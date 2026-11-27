#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
extern crate libsqlite3_sys as ffi;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
use sqlite_wasm_rs as ffi;

mod attach;
pub mod authorizer;
mod bind_collector;
pub(super) mod borrowed_connection;
mod collation_needed;
mod db_config;
pub(in crate::sqlite) mod error_information;
mod functions;
mod hooks;
mod limits;
#[cfg(all(
    test,
    feature = "std",
    not(all(target_family = "wasm", target_os = "unknown")),
    not(miri)
))]
#[allow(unsafe_code)]
mod oom_test_support;
mod owned_row;
mod pragmas;
mod raw;
mod row;
mod serialized_database;
pub(in crate::sqlite) mod sqlite_blob;
mod sqlite_value;
mod statement_iterator;
mod stmt;
mod trace;
mod update_hook;

pub use self::authorizer::{AuthorizerContext, AuthorizerDecision};
#[diesel_derives::__diesel_public_if(
    feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes"
)]
pub(in crate::sqlite) use self::bind_collector::SqliteBindCollector;
pub use self::bind_collector::SqliteBindValue;
#[cfg(feature = "i-implement-a-third-party-backend-and-opt-into-breaking-changes")]
pub use self::bind_collector::{OwnedSqliteBindValue, SqliteBindCollectorData, SqliteBindValueRef};
pub use self::collation_needed::{CollationNeededContext, SqliteTextRep};
pub use self::limits::SqliteLimit;
pub use self::pragmas::{AutoVacuumMode, WalCheckpointMode, WalCheckpointOutcome};
use self::raw::RawConnection;
pub use self::serialized_database::SerializedDatabase;
pub use self::sqlite_value::SqliteValue;
use self::statement_iterator::*;
use self::stmt::{Statement, StatementUse};
pub use self::trace::{SqliteTraceEvent, SqliteTraceFlags};
pub use self::update_hook::{
    SqliteChangeEvent, SqliteChangeOp, SqliteChangeOps, SqliteUpdateRouter,
};
use super::{BorrowedSqliteConnection, SqliteAggregateFunction};
use crate::connection::instrumentation::{DynInstrumentation, StrQueryHelper};
use crate::connection::statement_cache::StatementCache;
use crate::connection::*;
use crate::expression::QueryMetadata;
use crate::query_builder::*;
use crate::result::*;
use crate::sql_types::TypeMetadata;
use crate::sqlite::Sqlite;
use alloc::ffi::CString;
#[cfg(not(miri))]
use alloc::string::String;
use core::ffi as libc;
use core::num::NonZeroI64;

/// Connections for the SQLite backend. Unlike other backends, SQLite supported
/// connection URLs are:
///
/// - File paths (`test.db`)
/// - [URIs](https://sqlite.org/uri.html) (`file://test.db`)
/// - Special identifiers (`:memory:`)
///
/// SQLite has no SQLSTATE codes, so
/// [`DatabaseErrorInformation::sqlstate`] always returns `None`.
///
/// Errors carry the result code of the failed API call in
/// [`DatabaseErrorInformation::native_code`], the extended result code where
/// SQLite reports one, listed at <https://www.sqlite.org/rescode.html>.
///
/// # Supported loading model implementations
///
/// * [`DefaultLoadingMode`]
///
/// As `SqliteConnection` only supports a single loading mode implementation,
/// it is **not required** to explicitly specify a loading mode
/// when calling [`RunQueryDsl::load_iter()`] or [`LoadConnection::load`]
///
/// [`RunQueryDsl::load_iter()`]: crate::query_dsl::RunQueryDsl::load_iter
///
/// ## DefaultLoadingMode
///
/// `SqliteConnection` only supports a single loading mode, which loads
/// values row by row from the result set.
///
/// ```rust,dejadoc
/// # include!("../../doctest_setup.rs");
/// #
/// # // Reading the query result requires reading memory allocated by the
/// # // native sqlite library, which miri cannot track provenance for.
/// # #[cfg(miri)]
/// # fn main() {}
/// # #[cfg(not(miri))]
/// # fn main() {
/// #     run_test().unwrap();
/// # }
/// #
/// # fn run_test() -> QueryResult<()> {
/// #     use schema::users;
/// #     let connection = &mut establish_connection();
/// use diesel::connection::DefaultLoadingMode;
/// {
///     // scope to restrict the lifetime of the iterator
///     let iter1 = users::table.load_iter::<(i32, String), DefaultLoadingMode>(connection)?;
///
///     for r in iter1 {
///         let (id, name) = r?;
///         println!("Id: {} Name: {}", id, name);
///     }
/// }
///
/// // works without specifying the loading mode
/// let iter2 = users::table.load_iter::<(i32, String), _>(connection)?;
///
/// for r in iter2 {
///     let (id, name) = r?;
///     println!("Id: {} Name: {}", id, name);
/// }
/// #   Ok(())
/// # }
/// ```
///
/// This mode does **not support** creating
/// multiple iterators using the same connection.
///
/// ```compile_fail,dejadoc
/// # include!("../../doctest_setup.rs");
/// #
/// # fn main() {
/// #     run_test().unwrap();
/// # }
/// #
/// # fn run_test() -> QueryResult<()> {
/// #     use schema::users;
/// #     let connection = &mut establish_connection();
/// use diesel::connection::DefaultLoadingMode;
///
/// let iter1 = users::table.load_iter::<(i32, String), DefaultLoadingMode>(connection)?;
/// let iter2 = users::table.load_iter::<(i32, String), DefaultLoadingMode>(connection)?;
///
/// for r in iter1 {
///     let (id, name) = r?;
///     println!("Id: {} Name: {}", id, name);
/// }
///
/// for r in iter2 {
///     let (id, name) = r?;
///     println!("Id: {} Name: {}", id, name);
/// }
/// #   Ok(())
/// # }
/// ```
///
/// # Concurrency
///
/// By default, when running into a database lock, the operation will abort with a
/// `Database locked` error. However, it's possible to configure it for greater concurrency,
/// trading latency for not having to deal with retries yourself.
///
/// You can use this example as blue-print for which statements to run after establishing a connection.
/// It is **important** to run each `PRAGMA` in a single statement to make sure all of them apply
/// correctly. In addition the order of the `PRAGMA` statements is relevant to prevent timeout
/// issues for the later `PRAGMA` statements.
///
/// ```rust
/// # include!("../../doctest_setup.rs");
/// #
/// # fn main() {
/// #     run_test().unwrap();
/// # }
/// #
/// # fn run_test() -> QueryResult<()> {
/// #     use schema::users;
/// use diesel::connection::SimpleConnection;
/// use diesel::sqlite::WalCheckpointMode;
/// let conn = &mut establish_connection();
/// // see https://fractaledmind.github.io/2023/09/07/enhancing-rails-sqlite-fine-tuning/
/// // sleep if the database is busy, this corresponds to up to 2 seconds sleeping time.
/// conn.batch_execute("PRAGMA busy_timeout = 2000;")?;
/// // better write-concurrency
/// conn.batch_execute("PRAGMA journal_mode = WAL;")?;
/// // fsync only in critical moments
/// conn.batch_execute("PRAGMA synchronous = NORMAL;")?;
/// // write WAL changes back every 1000 pages, for an in average 1MB WAL file.
/// // May affect readers if number is increased
/// conn.batch_execute("PRAGMA wal_autocheckpoint = 1000;")?;
/// // free some space by truncating possibly massive WAL files from the last run
/// conn.wal_checkpoint(None, WalCheckpointMode::Truncate)?;
/// #   Ok(())
/// # }
/// ```
#[allow(missing_debug_implementations)]
#[cfg(feature = "__sqlite-shared")]
pub struct SqliteConnection {
    // statement_cache needs to be before raw_connection
    // otherwise we will get errors about open statements before closing the
    // connection itself
    statement_cache: StatementCache<Sqlite, Statement>,
    raw_connection: RawConnection,
    transaction_state: AnsiTransactionManager,
    // this exists for the sole purpose of implementing `WithMetadataLookup` trait
    // and avoiding static mut which will be deprecated in 2024 edition
    metadata_lookup: (),
    instrumentation: DynInstrumentation,
}

// This relies on the invariant that RawConnection or Statement are never
// leaked. If a reference to one of those was held on a different thread, this
// would not be thread safe.
#[allow(unsafe_code)]
unsafe impl Send for SqliteConnection {}

impl SimpleConnection for SqliteConnection {
    /// Executes the statements of `query` one at a time and stops at the first error.
    ///
    /// Each statement gets its own [`StartQuery`](InstrumentationEvent::StartQuery) and
    /// [`FinishQuery`](InstrumentationEvent::FinishQuery) events, and statements without
    /// SQL (whitespace, comments, `;`) get none. `StartQuery` follows the statement's
    /// preparation, as SQLite only knows where a statement ends once it has prepared it,
    /// so effects SQLite performs while preparing (some `PRAGMA`s, the authorizer) precede
    /// it. A statement that fails to prepare is reported with the whole rest of `query`.
    fn batch_execute(&mut self, query: &str) -> QueryResult<()> {
        if self.transaction_state.status.is_rolled_back_by_database() {
            return Err(Error::TransactionRolledBackByDatabase);
        }
        let sql = match CString::new(query) {
            Ok(sql) => sql,
            Err(error) => return self.report_batch_statement(query, || Err(error.into())),
        };
        let mut start = 0;
        loop {
            // The whitespace `sqlite3_exec` skips, so event text starts at the statement.
            start += query.as_bytes()[start..]
                .iter()
                .take_while(|byte| matches!(byte, b'\t'..=b'\r' | b' '))
                .count();
            if start == query.len() {
                return Ok(());
            }
            let (statement, end) =
                match Statement::prepare_first(&self.raw_connection, &sql, start, 0) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        return self.report_batch_statement(&query[start..], || Err(error));
                    }
                };
            let text = query
                .get(start..end)
                .filter(|text| !text.is_empty())
                .expect("SQLite consumes at least one token of non-blank text");
            start = end;
            if let Some(statement) = statement {
                self.report_batch_statement(text, || statement.run_to_completion())?;
            }
        }
    }
}

impl SqliteConnection {
    /// Runs one `batch_execute` statement between its instrumentation events.
    fn report_batch_statement(
        &mut self,
        text: &str,
        run: impl FnOnce() -> QueryResult<()>,
    ) -> QueryResult<()> {
        self.instrumentation
            .on_connection_event(InstrumentationEvent::StartQuery {
                query: &StrQueryHelper::new(text),
            });
        let result = run();
        self.instrumentation
            .on_connection_event(InstrumentationEvent::FinishQuery {
                query: &StrQueryHelper::new(text),
                error: result.as_ref().err(),
            });
        if result.is_err() && self.raw_connection.is_autocommit() {
            // SQLite ends the transaction on some failures, e.g. an aborting commit hook.
            self.transaction_state.status.set_rolled_back_by_database();
        }
        result
    }
}

impl ConnectionSealed for SqliteConnection {}

impl Connection for SqliteConnection {
    type Backend = Sqlite;
    type TransactionManager = AnsiTransactionManager;

    /// Establish a connection to the database specified by `database_url`.
    ///
    /// See [SqliteConnection] for supported `database_url`.
    ///
    /// If the database does not exist, this method will try to
    /// create a new database and then establish a connection to it.
    ///
    /// ## WASM support
    ///
    /// If you plan to use this connection type on the `wasm32-unknown-unknown` target please
    /// make sure to read the following notes:
    ///
    /// * The database is stored in memory by default.
    /// * With `sqlite-wasm-rs` 0.6, enable its `wasm-bindgen` feature to use the
    ///   built-in host functions, or provide your own.
    /// * Persistent VFS (Virtual File Systems) is optional,
    ///   see <https://github.com/Spxg/sqlite-wasm-rs> for details
    fn establish(database_url: &str) -> ConnectionResult<Self> {
        let mut instrumentation = DynInstrumentation::default_instrumentation();
        instrumentation.on_connection_event(InstrumentationEvent::StartEstablishConnection {
            url: database_url,
        });

        let establish_result = Self::establish_inner(database_url);
        instrumentation.on_connection_event(InstrumentationEvent::FinishEstablishConnection {
            url: database_url,
            error: establish_result.as_ref().err(),
        });
        let mut conn = establish_result?;
        conn.instrumentation = instrumentation;
        Ok(conn)
    }

    fn execute_returning_count<T>(&mut self, source: &T) -> QueryResult<usize>
    where
        T: QueryFragment<Self::Backend> + QueryId,
    {
        let statement_use = self.prepared_query(source)?;
        statement_use.run().and_then(|_| {
            self.raw_connection
                .rows_affected_by_last_query()
                .map_err(Error::DeserializationError)
        })
    }

    fn transaction_state(&mut self) -> &mut AnsiTransactionManager
    where
        Self: Sized,
    {
        &mut self.transaction_state
    }

    fn has_open_database_transaction(&self) -> bool {
        self.in_transaction()
    }

    fn instrumentation(&mut self) -> &mut dyn Instrumentation {
        &mut *self.instrumentation
    }

    fn set_instrumentation(&mut self, instrumentation: impl Instrumentation) {
        self.instrumentation = instrumentation.into();
    }

    fn set_prepared_statement_cache_size(&mut self, size: CacheSize) {
        self.statement_cache.set_cache_size(size);
    }
}

impl LoadConnection<DefaultLoadingMode> for SqliteConnection {
    type Cursor<'conn, 'query> = StatementIterator<'conn, 'query>;
    type Row<'conn, 'query> = self::row::SqliteRow<'conn, 'query>;

    fn load<'conn, 'query, T>(
        &'conn mut self,
        source: T,
    ) -> QueryResult<Self::Cursor<'conn, 'query>>
    where
        T: Query + QueryFragment<Self::Backend> + QueryId + 'query,
        Self::Backend: QueryMetadata<T::SqlType>,
    {
        let statement = self.prepared_query(source)?;

        Ok(StatementIterator::new(statement))
    }
}

impl WithMetadataLookup for SqliteConnection {
    fn metadata_lookup(&mut self) -> &mut <Sqlite as TypeMetadata>::MetadataLookup {
        &mut self.metadata_lookup
    }
}

#[cfg(feature = "r2d2")]
impl crate::r2d2::R2D2Connection for crate::sqlite::SqliteConnection {
    fn ping(&mut self) -> QueryResult<()> {
        use crate::RunQueryDsl;

        crate::r2d2::CheckConnectionQuery.execute(self).map(|_| ())
    }

    fn is_broken(&mut self) -> bool {
        AnsiTransactionManager::is_broken_transaction_manager(self)
    }
}

impl MultiConnectionHelper for SqliteConnection {
    fn to_any<'a>(
        lookup: &mut <Self::Backend as crate::sql_types::TypeMetadata>::MetadataLookup,
    ) -> &mut (dyn core::any::Any + 'a) {
        lookup
    }

    fn from_any(
        lookup: &mut dyn core::any::Any,
    ) -> Option<&mut <Self::Backend as crate::sql_types::TypeMetadata>::MetadataLookup> {
        lookup.downcast_mut()
    }
}

/// The decision returned by an [`on_commit`](SqliteConnection::on_commit)
/// callback, controlling whether a pending commit completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitDecision {
    /// Let the commit proceed normally.
    Proceed,
    /// Convert the commit into a rollback.
    Rollback,
}

/// The decision returned by an [`on_progress`](SqliteConnection::on_progress)
/// callback, controlling whether a long-running query keeps executing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressDecision {
    /// Let the query continue executing.
    Continue,
    /// Interrupt the query (causes `SQLITE_INTERRUPT`).
    Interrupt,
}

/// The decision returned by an [`on_busy`](SqliteConnection::on_busy)
/// callback when the database is locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyDecision {
    /// Retry the locked operation.
    Retry,
    /// Give up, returning `SQLITE_BUSY` to the caller.
    GiveUp,
}

impl SqliteConnection {
    /// Returns the version of the SQLite library this connection runs on.
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../../doctest_setup.rs");
    /// use diesel::connection::DatabaseVersion;
    /// #
    /// # fn main() {
    /// #     let conn = &mut establish_connection();
    /// let supports_jsonb = conn.version() >= DatabaseVersion::new(3, 45, 0);
    /// # }
    /// ```
    pub fn version(&self) -> DatabaseVersion {
        let version = raw::library_version_number();
        DatabaseVersion::new(
            version / 1_000_000,
            version / 1_000 % 1_000,
            version % 1_000,
        )
    }

    /// Run a transaction with `BEGIN IMMEDIATE`
    ///
    /// This method will return an error if a transaction is already open.
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../../doctest_setup.rs");
    /// #
    /// # fn main() {
    /// #     run_test().unwrap();
    /// # }
    /// #
    /// # fn run_test() -> QueryResult<()> {
    /// #     let mut conn = SqliteConnection::establish(":memory:").unwrap();
    /// conn.immediate_transaction(|conn| {
    ///     // Do stuff in a transaction
    ///     Ok(())
    /// })
    /// # }
    /// ```
    pub fn immediate_transaction<T, E, F>(&mut self, f: F) -> Result<T, E>
    where
        F: FnOnce(&mut Self) -> Result<T, E>,
        E: From<Error>,
    {
        self.transaction_sql(f, "BEGIN IMMEDIATE")
    }

    /// Run a transaction with `BEGIN EXCLUSIVE`
    ///
    /// This method will return an error if a transaction is already open.
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../../doctest_setup.rs");
    /// #
    /// # fn main() {
    /// #     run_test().unwrap();
    /// # }
    /// #
    /// # fn run_test() -> QueryResult<()> {
    /// #     let mut conn = SqliteConnection::establish(":memory:").unwrap();
    /// conn.exclusive_transaction(|conn| {
    ///     // Do stuff in a transaction
    ///     Ok(())
    /// })
    /// # }
    /// ```
    pub fn exclusive_transaction<T, E, F>(&mut self, f: F) -> Result<T, E>
    where
        F: FnOnce(&mut Self) -> Result<T, E>,
        E: From<Error>,
    {
        self.transaction_sql(f, "BEGIN EXCLUSIVE")
    }

    /// Returns the rowid of the most recent successful INSERT on this connection.
    ///
    /// Returns `None` if no successful INSERT into a rowid table has been performed
    /// on this connection, and `Some(rowid)` otherwise.
    ///
    /// See [the SQLite documentation](https://www.sqlite.org/c3ref/last_insert_rowid.html)
    /// for details.
    ///
    /// # Caveats
    /// - Inserts into `WITHOUT ROWID` tables are not recorded
    /// - Failed `INSERT` (constraint violations) do not change the value
    /// - `INSERT OR REPLACE` always updates the value
    /// - Within triggers, returns the rowid of the trigger's INSERT;
    ///   reverts after the trigger completes
    ///
    /// # Example
    /// ```rust
    /// # include!("../../doctest_setup.rs");
    /// # fn main() {
    /// #     run_test().unwrap();
    /// # }
    /// # fn run_test() -> QueryResult<()> {
    /// use core::num::NonZeroI64;
    /// use diesel::connection::SimpleConnection;
    /// let conn = &mut SqliteConnection::establish(":memory:").unwrap();
    /// conn.batch_execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")?;
    /// conn.batch_execute("INSERT INTO users (name) VALUES ('Sean')")?;
    /// let rowid = conn.last_insert_rowid();
    /// assert_eq!(rowid, NonZeroI64::new(1));
    /// conn.batch_execute("INSERT INTO users (name) VALUES ('Tess')")?;
    /// let rowid = conn.last_insert_rowid();
    /// assert_eq!(rowid, NonZeroI64::new(2));
    /// # Ok(())
    /// # }
    /// ```
    pub fn last_insert_rowid(&self) -> Option<NonZeroI64> {
        NonZeroI64::new(self.raw_connection.last_insert_rowid())
    }

    /// Returns whether SQLite has a transaction open on this connection,
    /// which is the case whenever [autocommit mode] is disabled.
    ///
    /// The answer comes from SQLite itself, so it also covers transactions
    /// opened or closed by SQL text such as `BEGIN`, `SAVEPOINT` or `COMMIT`,
    /// and transactions SQLite rolled back on its own. Diesel's transaction
    /// manager does not track those.
    ///
    /// [autocommit mode]: https://www.sqlite.org/c3ref/get_autocommit.html
    ///
    /// # Example
    ///
    /// ```rust
    /// # include!("../../doctest_setup.rs");
    /// # fn main() {
    /// #     run_test().unwrap();
    /// # }
    /// # fn run_test() -> QueryResult<()> {
    /// use diesel::connection::SimpleConnection;
    /// let conn = &mut SqliteConnection::establish(":memory:").unwrap();
    /// assert!(!conn.in_transaction());
    /// conn.batch_execute("BEGIN")?;
    /// assert!(conn.in_transaction());
    /// conn.batch_execute("COMMIT")?;
    /// assert!(!conn.in_transaction());
    /// # Ok(())
    /// # }
    /// ```
    pub fn in_transaction(&self) -> bool {
        !self.raw_connection.is_autocommit()
    }

    fn transaction_sql<T, E, F>(&mut self, f: F, sql: &str) -> Result<T, E>
    where
        F: FnOnce(&mut Self) -> Result<T, E>,
        E: From<Error>,
    {
        AnsiTransactionManager::begin_transaction_sql(&mut *self, sql)?;
        match f(&mut *self) {
            Ok(value) => {
                AnsiTransactionManager::commit_transaction(&mut *self)?;
                Ok(value)
            }
            Err(e) => {
                AnsiTransactionManager::rollback_transaction(&mut *self)?;
                Err(e)
            }
        }
    }

    fn prepared_query<'conn, 'query, T>(
        &'conn mut self,
        source: T,
    ) -> QueryResult<StatementUse<'conn, 'query>>
    where
        T: QueryFragment<Sqlite> + QueryId + 'query,
    {
        if self.transaction_state.status.is_rolled_back_by_database() {
            return Err(Error::TransactionRolledBackByDatabase);
        }
        self.instrumentation
            .on_connection_event(InstrumentationEvent::StartQuery {
                query: &crate::debug_query(&source),
            });
        let raw_connection = &self.raw_connection;
        let cache = &mut self.statement_cache;
        let statement = match cache.cached_statement(
            &source,
            &Sqlite,
            &[],
            raw_connection,
            Statement::prepare,
            &mut *self.instrumentation,
        ) {
            Ok(statement) => statement,
            Err(e) => {
                self.instrumentation
                    .on_connection_event(InstrumentationEvent::FinishQuery {
                        query: &crate::debug_query(&source),
                        error: Some(&e),
                    });

                return Err(e);
            }
        };

        StatementUse::bind(
            statement,
            source,
            &mut *self.instrumentation,
            &mut self.transaction_state,
        )
    }

    /// Serialize the current SQLite database into a byte buffer.
    ///
    /// The serialized data is identical to the data that would be written to disk if the database
    /// was saved in a file.
    ///
    /// # Returns
    ///
    /// This function returns a [`SerializedDatabase`] wrapping the serialized
    /// bytes. If SQLite fails to read the database (for example because another
    /// connection locks it) or to allocate the buffer holding the bytes, the
    /// failure is reported by [`SerializedDatabase::try_as_slice`].
    pub fn serialize_database_to_buffer(&mut self) -> SerializedDatabase {
        self.raw_connection.serialize()
    }

    /// Deserialize an SQLite database from a byte buffer.
    ///
    /// This function takes a byte slice and attempts to deserialize it into a SQLite database.
    /// If successful, the database is loaded into the connection. If the deserialization fails,
    /// an error is returned.
    ///
    /// The database is opened in READONLY mode.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use diesel::sqlite::SerializedDatabase;
    /// # use diesel::sqlite::SqliteConnection;
    /// # use diesel::result::QueryResult;
    /// # use diesel::sql_query;
    /// # use diesel::Connection;
    /// # use diesel::RunQueryDsl;
    /// # fn main() {
    /// let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    ///
    /// sql_query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, email TEXT)")
    ///     .execute(connection).unwrap();
    /// sql_query("INSERT INTO users (name, email) VALUES ('John Doe', 'john.doe@example.com'), ('Jane Doe', 'jane.doe@example.com')")
    ///     .execute(connection).unwrap();
    ///
    /// // Serialize the database to a byte vector
    /// let serialized_db: SerializedDatabase = connection.serialize_database_to_buffer();
    ///
    /// // Create a new in-memory SQLite database
    /// let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    ///
    /// // Deserialize the byte vector into the new database
    /// connection.deserialize_readonly_database_from_buffer(serialized_db.try_as_slice().unwrap()).unwrap();
    /// #
    /// # }
    /// ```
    // TODO: Diesel 3.0 This signature needs to change, we want to expose more options (schema name, readonly)
    // and also ensure that this is not as unsafe as the current construct anymore. Maybe just accept a owned buffer or static pointer
    // only instead? (So `Cow<'static, [u8]>`?)
    #[allow(unsafe_code)]
    pub fn deserialize_readonly_database_from_buffer(&mut self, data: &[u8]) -> QueryResult<()> {
        self.raw_connection.deserialize(data)
    }

    /// Provides temporary access to the raw SQLite database connection handle.
    ///
    /// This method provides a way to access the underlying `sqlite3` pointer,
    /// enabling direct use of the SQLite C API for advanced features that
    /// Diesel does not wrap, such as the [session extension](https://www.sqlite.org/sessionintro.html),
    /// [hooks](https://www.sqlite.org/c3ref/update_hook.html), or other advanced APIs.
    ///
    /// # Why Diesel Doesn't Wrap These APIs
    ///
    /// Certain SQLite features, such as the session extension, are **optional** and only
    /// available when SQLite is compiled with specific flags (e.g., `-DSQLITE_ENABLE_SESSION`
    /// and `-DSQLITE_ENABLE_PREUPDATE_HOOK` for sessions). These compile-time options determine
    /// whether the corresponding C API functions exist in the SQLite library's ABI.
    ///
    /// Because Diesel must work with any SQLite library at runtime—including system-provided
    /// libraries that may lack these optional features—it **cannot safely provide wrappers**
    /// for APIs that may or may not exist. Doing so would either:
    ///
    /// - Cause **linker errors** at compile time if the user's `libsqlite3-sys` wasn't compiled
    ///   with the required flags, or
    /// - Cause **undefined behavior** at runtime if Diesel called functions that don't exist
    ///   in the linked library.
    ///
    /// While feature gates could theoretically solve this problem, Diesel already has an
    /// extensive API surface with many existing feature combinations. Each new feature gate
    /// adds a **combinatorial explosion** of test configurations that must be validated,
    /// making the library increasingly difficult to maintain. Therefore, exposing the raw
    /// connection is the preferred approach for niche SQLite features.
    ///
    /// By exposing the raw connection handle, Diesel allows users who **know** they have
    /// access to a properly configured SQLite build to use these advanced features directly
    /// through their own FFI bindings.
    ///
    /// # Safety
    ///
    /// This method is marked `unsafe` because improper use of the raw connection handle
    /// can lead to undefined behavior. The caller must ensure that:
    ///
    /// - The connection handle is **not closed** during the callback.
    /// - The connection handle is **not stored** beyond the callback's scope.
    /// - Concurrent access rules are respected (SQLite connections are not thread-safe
    ///   unless using serialized threading mode).
    /// - **Transaction state is not modified** — do not execute `BEGIN`, `COMMIT`,
    ///   `ROLLBACK`, or `SAVEPOINT` statements via the raw handle. Diesel's
    ///   [`AnsiTransactionManager`] tracks transaction nesting internally, and
    ///   bypassing it will cause Diesel's view of the transaction state to diverge
    ///   from SQLite's actual state.
    /// - **Diesel's prepared statements are not disturbed** — do not call
    ///   `sqlite3_finalize()` or `sqlite3_reset()` on statements that belong to
    ///   Diesel's `StatementCache`. Doing so will cause use-after-free or
    ///   double-free when Diesel later accesses those statements.
    ///
    /// [`AnsiTransactionManager`]: crate::connection::AnsiTransactionManager
    ///
    /// # Example
    ///
    /// ```rust
    /// use diesel::sqlite::SqliteConnection;
    /// use diesel::Connection;
    ///
    /// let mut conn = SqliteConnection::establish(":memory:").unwrap();
    ///
    /// // SAFETY: We do not close or store the connection handle,
    /// // and we do not modify Diesel-managed state (transactions, cached statements).
    /// let is_valid = unsafe {
    ///     conn.with_raw_connection(|raw_conn| {
    ///         // The raw connection pointer can be passed to SQLite C API functions
    ///         // from your own `libsqlite3-sys` (native) or `sqlite-wasm-rs` (WASM)
    ///         // dependency — for example, `sqlite3_get_autocommit(raw_conn)` or
    ///         // `sqlite3session_create(raw_conn, ...)`.
    ///         !raw_conn.is_null()
    ///     })
    /// };
    /// assert!(is_valid);
    /// ```
    ///
    /// # Platform Notes
    ///
    /// This method works identically on both native and WASM targets. However,
    /// you must depend on the appropriate FFI crate for your target:
    ///
    /// - **Native**: Add `libsqlite3-sys` as a dependency
    /// - **WASM** (`wasm32-unknown-unknown`): Add `sqlite-wasm-rs` as a dependency
    ///
    /// Both crates expose a compatible `sqlite3` type that can be used with the
    /// pointer returned by this method.
    #[allow(unsafe_code)]
    pub unsafe fn with_raw_connection<R, F>(&mut self, f: F) -> R
    where
        F: FnOnce(*mut ffi::sqlite3) -> R,
    {
        f(self.raw_connection.internal_connection.as_ptr())
    }

    /// Runs `f` with a borrowed `SqliteConnection` wrapping `db`, giving SQLite
    /// callbacks the full connection API. Statements prepared during `f` are
    /// finalized on return, but `db` is left open, since SQLite owns it.
    ///
    /// # Safety
    ///
    /// `db` must be a valid `sqlite3` handle that stays open for the duration
    /// of the call.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn with_borrowed_connection<R>(
        db: core::ptr::NonNull<ffi::sqlite3>,
        f: impl FnOnce(&'_ mut BorrowedSqliteConnection) -> R,
    ) -> R {
        let mut conn = BorrowedSqliteConnection::new(RawConnection::from_ptr(db));

        let result = f(&mut conn);

        unsafe {
            // SAFETY: We don't move out the connection, we only call a function
            // that accesses the underlying state

            // The borrowed connection is discarded without committing or rolling
            // back, so a transaction left open by `f` would leak onto the handle.
            assert!(
                matches!(
                    AnsiTransactionManager::transaction_manager_status_mut(conn.inner_mut())
                        .transaction_depth(),
                    Ok(None)
                ),
                "callback must not leave an open transaction on the borrowed connection"
            );
        }

        result
    }

    fn register_diesel_sql_functions(&self) -> QueryResult<()> {
        // When running under miri with a native libsqlite3 (see
        // `-Zmiri-native-lib`), native code is not allowed to call back into
        // Rust. Registering `diesel_manage_updated_at` hands a Rust function
        // pointer to sqlite, whose `xDestroy` callback is invoked by native
        // code when the connection is closed, which miri rejects. As miri is
        // only used to run a subset of the test suite, we skip the registration
        // entirely in that case.
        #[cfg(miri)]
        return Ok(());

        #[cfg(not(miri))]
        {
            use crate::sql_types::{Integer, Text};

            // This function has side effects (creates triggers), so it should not
            // be deterministic. We use DIRECTONLY to prevent it from being called
            // from malicious schema objects in untrusted databases.
            self.raw_connection
                .register_sql_function::<_, i32, Integer>(
                    "diesel_manage_updated_at",
                    1,
                    crate::sqlite::SqliteFunctionBehavior::DIRECTONLY,
                    |conn, args| {
                        let table_name: String = functions::build_sql_function_args::<Text, _>(
                            args,
                            conn.internal_connection,
                        )?;
                        // The template wraps every use in `"`, so doubling embedded
                        // quotes keeps the argument a single identifier.
                        let sql = alloc::format!(
                            include_str!("diesel_manage_updated_at.sql"),
                            table_name = table_name.replace('"', "\"\"")
                        );
                        Statement::prepare(
                            conn,
                            &sql,
                            crate::connection::statement_cache::PrepareForCache::No,
                            &[],
                        )?
                        .run_to_completion()?;
                        Ok(0) // have to return *something*
                    },
                )
        }
    }

    fn establish_inner(database_url: &str) -> Result<SqliteConnection, ConnectionError> {
        use crate::result::ConnectionError::CouldntSetupConfiguration;
        let raw_connection = RawConnection::establish(database_url)?;
        let conn = Self {
            statement_cache: StatementCache::new(),
            raw_connection,
            transaction_state: AnsiTransactionManager::default(),
            metadata_lookup: (),
            instrumentation: DynInstrumentation::none(),
        };
        conn.register_diesel_sql_functions()
            .map_err(CouldntSetupConfiguration)?;
        // Builds with `SQLITE_ENABLE_FTS3_TOKENIZER` let SQL text pass `fts3_tokenizer()` a pointer to call, and SQLite before 3.12 has no switch.
        let _ = conn
            .raw_connection
            .set_db_config_bool(ffi::SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER, false);
        Ok(conn)
    }
}

fn error_message(err_code: libc::c_int) -> &'static str {
    ffi::code_to_str(err_code)
}

/// Leaves a cached statement unreset after a failed step, so finalizing it fails.
#[cfg(all(test, not(miri)))]
#[allow(unsafe_code)]
pub(in crate::sqlite) fn leak_failed_cursor(conn: &mut SqliteConnection) {
    use crate::connection::SimpleConnection;
    use crate::query_builder::{AstPass, QueryFragment, QueryId};

    /// Overflows `abs` on its second row. Zero-sized, so the statement owns no heap memory.
    struct OverflowQuery;

    impl QueryId for OverflowQuery {
        type QueryId = Self;
        const HAS_STATIC_QUERY_ID: bool = true;
    }

    impl QueryFragment<Sqlite> for OverflowQuery {
        fn walk_ast<'b>(&'b self, mut pass: AstPass<'_, 'b, Sqlite>) -> QueryResult<()> {
            pass.push_sql("SELECT abs(n) FROM overflow_numbers ORDER BY id");
            Ok(())
        }
    }

    // `Box::new` doesn't allocate for a zero-sized query, so `mem::forget` below leaks nothing.
    const _: () = assert!(core::mem::size_of::<OverflowQuery>() == 0);

    conn.batch_execute(
        "CREATE TEMP TABLE IF NOT EXISTS overflow_numbers (id INTEGER PRIMARY KEY, n BIGINT);
         INSERT OR IGNORE INTO overflow_numbers VALUES (1, 1), (2, -9223372036854775808);",
    )
    .unwrap();
    let mut stmt = conn.prepared_query(OverflowQuery).unwrap();
    // SAFETY: `first_step = true` clears the cached column names, so no stale pointer survives.
    let first = unsafe { stmt.step(true) };
    assert!(matches!(first, Ok(true)));
    // A failed first step resets the statement, so the overflow is on the second row.
    // SAFETY: `first_step = true` clears the cached column names, so no stale pointer survives.
    let second = unsafe { stmt.step(true) };
    assert!(second.is_err());
    // The query is cached (static query id) and binds nothing, so skipping the drop only
    // skips the reset: the cache keeps the failed statement and no memory is leaked.
    core::mem::forget(stmt);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::sql;
    use crate::prelude::*;
    use crate::sql_types::{Integer, Text};
    #[cfg(not(miri))]
    use crate::test_helpers::format_error;

    fn connection() -> SqliteConnection {
        SqliteConnection::establish(":memory:").unwrap()
    }

    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    fn with_raw_connection_can_return_values() {
        let connection = &mut connection();

        // SAFETY: We only read connection status, which doesn't modify state.
        let autocommit_status = unsafe {
            connection.with_raw_connection(|raw_conn| ffi::sqlite3_get_autocommit(raw_conn))
        };

        // Outside a transaction, autocommit should be enabled (returns non-zero)
        assert_ne!(autocommit_status, 0, "Expected autocommit to be enabled");
    }

    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    fn with_raw_connection_works_after_diesel_operations() {
        let connection = &mut connection();

        // First, do some Diesel operations
        crate::sql_query("CREATE TABLE test_table (id INTEGER PRIMARY KEY, value TEXT)")
            .execute(connection)
            .unwrap();
        crate::sql_query("INSERT INTO test_table (value) VALUES ('hello')")
            .execute(connection)
            .unwrap();

        // SAFETY: We only read the last insert rowid, which is a read-only operation.
        let last_rowid = unsafe {
            connection.with_raw_connection(|raw_conn| ffi::sqlite3_last_insert_rowid(raw_conn))
        };

        assert_eq!(last_rowid, 1, "Last insert rowid should be 1");

        // Verify Diesel still works after using raw connection
        let count: i64 = sql::<crate::sql_types::BigInt>("SELECT COUNT(*) FROM test_table")
            .get_result(connection)
            .unwrap();
        assert_eq!(count, 1);
    }

    #[diesel_test_helper::test]
    fn in_transaction_follows_transaction_control_sql() {
        let connection = &mut connection();
        assert!(!connection.in_transaction());

        connection.batch_execute("BEGIN").unwrap();
        assert!(connection.in_transaction());
        connection.batch_execute("COMMIT").unwrap();
        assert!(!connection.in_transaction());

        // The query DSL cannot express transaction control, and the prepared
        // statement path is the one under test here.
        crate::sql_query("BEGIN").execute(connection).unwrap();
        assert!(connection.in_transaction());
        crate::sql_query("ROLLBACK").execute(connection).unwrap();
        assert!(!connection.in_transaction());

        connection.batch_execute("SAVEPOINT outer_sp").unwrap();
        assert!(connection.in_transaction());
        connection.batch_execute("ROLLBACK TO outer_sp").unwrap();
        assert!(connection.in_transaction());
        connection.batch_execute("RELEASE outer_sp").unwrap();
        assert!(!connection.in_transaction());
    }

    // The failing statement makes Diesel read SQLite's error message, which miri
    // cannot track when running with a native libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))]
    #[diesel_test_helper::test]
    fn in_transaction_is_false_after_sqlite_rolls_back() {
        let connection = &mut connection();
        connection
            .batch_execute(
                "CREATE TABLE unique_value(value INTEGER UNIQUE ON CONFLICT ROLLBACK);
                 INSERT INTO unique_value VALUES (1);
                 BEGIN",
            )
            .unwrap();
        assert!(connection.in_transaction());

        assert!(
            connection
                .batch_execute("INSERT INTO unique_value VALUES (1)")
                .is_err()
        );
        assert!(!connection.in_transaction());
    }

    #[diesel_test_helper::test]
    fn in_transaction_follows_managed_transactions() {
        let connection = &mut connection();

        connection
            .transaction::<_, Error, _>(|connection| {
                assert!(connection.in_transaction());
                connection.transaction::<_, Error, _>(|connection| {
                    assert!(connection.in_transaction());
                    Ok(())
                })?;
                assert!(connection.in_transaction());
                Ok(())
            })
            .unwrap();
        assert!(!connection.in_transaction());

        let result = connection.transaction::<(), _, _>(|connection| {
            assert!(connection.in_transaction());
            Err(Error::RollbackTransaction)
        });
        assert_eq!(result, Err(Error::RollbackTransaction));
        assert!(!connection.in_transaction());
    }

    crate::table! {
        batch_records (value) {
            value -> Integer,
        }
    }

    /// A `StartQuery` (`true`) or `FinishQuery` (`false`) event with its text and error message.
    type QueryEvent = (bool, String, Option<String>);

    fn start(query: &str) -> QueryEvent {
        (true, query.into(), None)
    }

    fn finish(query: &str, error: Option<&str>) -> QueryEvent {
        (false, query.into(), error.map(Into::into))
    }

    fn record_query_events(
        connection: &mut SqliteConnection,
    ) -> std::sync::Arc<std::sync::Mutex<Vec<QueryEvent>>> {
        let events = std::sync::Arc::<std::sync::Mutex<Vec<QueryEvent>>>::default();
        let sink = std::sync::Arc::clone(&events);
        connection.set_instrumentation(move |event: InstrumentationEvent<'_>| {
            let event = match event {
                InstrumentationEvent::StartQuery { query, .. } => start(&query.to_string()),
                InstrumentationEvent::FinishQuery { query, error, .. } => (
                    false,
                    query.to_string(),
                    error.map(alloc::string::ToString::to_string),
                ),
                _ => return,
            };
            sink.lock().unwrap().push(event);
        });
        events
    }

    fn take_query_events(events: &std::sync::Mutex<Vec<QueryEvent>>) -> Vec<QueryEvent> {
        core::mem::take(&mut *events.lock().unwrap())
    }

    fn batch_values(connection: &mut SqliteConnection) -> Vec<i32> {
        batch_records::table
            .select(batch_records::value)
            .order(batch_records::value)
            .load(connection)
            .unwrap()
    }

    #[diesel_test_helper::test]
    fn batch_execute_reports_each_statement() {
        let connection = &mut connection();
        let events = record_query_events(connection);

        connection
            .batch_execute(
                "CREATE TABLE batch_records(value INTEGER UNIQUE);
                 INSERT INTO batch_records VALUES (1);INSERT INTO batch_records VALUES (2);
                 -- trailing comment
                 /* tail */ ;",
            )
            .unwrap();
        assert_eq!(
            take_query_events(&events),
            [
                start("CREATE TABLE batch_records(value INTEGER UNIQUE);"),
                finish("CREATE TABLE batch_records(value INTEGER UNIQUE);", None),
                start("INSERT INTO batch_records VALUES (1);"),
                finish("INSERT INTO batch_records VALUES (1);", None),
                start("INSERT INTO batch_records VALUES (2);"),
                finish("INSERT INTO batch_records VALUES (2);", None),
            ]
        );

        connection.batch_execute("").unwrap();
        connection
            .batch_execute(" \n-- a comment\n/* another */ ; ;")
            .unwrap();
        assert_eq!(take_query_events(&events), []);
        assert_eq!(batch_values(connection), [1, 2]);
    }

    #[diesel_test_helper::test]
    fn batch_execute_reports_a_trigger_definition_as_one_statement() {
        const TRIGGER: &str = "CREATE TRIGGER expand AFTER INSERT ON batch_records \
            WHEN new.value = 1 BEGIN INSERT INTO batch_records VALUES (2); \
            INSERT INTO batch_records VALUES (3); END;";
        let connection = &mut connection();
        connection
            .batch_execute("CREATE TABLE batch_records(value INTEGER UNIQUE)")
            .unwrap();
        let events = record_query_events(connection);

        connection
            .batch_execute(&format!(
                "{TRIGGER}INSERT INTO batch_records VALUES (1);PRAGMA table_info(batch_records);"
            ))
            .unwrap();
        assert_eq!(
            take_query_events(&events),
            [
                start(TRIGGER),
                finish(TRIGGER, None),
                start("INSERT INTO batch_records VALUES (1);"),
                finish("INSERT INTO batch_records VALUES (1);", None),
                start("PRAGMA table_info(batch_records);"),
                finish("PRAGMA table_info(batch_records);", None),
            ]
        );
        assert_eq!(batch_values(connection), [1, 2, 3]);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // reads the error message allocated by the native library
    fn batch_execute_stops_at_the_first_failing_statement() {
        let connection = &mut connection();
        connection
            .batch_execute("CREATE TABLE batch_records(value INTEGER UNIQUE)")
            .unwrap();
        let events = record_query_events(connection);

        let result = connection.batch_execute(
            "INSERT INTO batch_records VALUES (1);\
             INSERT INTO batch_records VALUES (1);\
             INSERT INTO batch_records VALUES (3);",
        );
        assert!(
            matches!(
                &result,
                Err(Error::DatabaseError(DatabaseErrorKind::UniqueViolation, info))
                    if info.message() == "UNIQUE constraint failed: batch_records.value"
            ),
            "{result:?}"
        );
        assert_eq!(
            take_query_events(&events),
            [
                start("INSERT INTO batch_records VALUES (1);"),
                finish("INSERT INTO batch_records VALUES (1);", None),
                start("INSERT INTO batch_records VALUES (1);"),
                finish(
                    "INSERT INTO batch_records VALUES (1);",
                    Some("UNIQUE constraint failed: batch_records.value")
                ),
            ]
        );
        assert_eq!(batch_values(connection), [1]);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // reads the error message allocated by the native library
    fn batch_execute_reports_a_failed_preparation_with_the_unexecuted_rest() {
        const MISSING: &str =
            "INSERT INTO missing VALUES (2);INSERT INTO batch_records VALUES (3);";
        const BROKEN: &str = "SELECT FROM broken;INSERT INTO batch_records VALUES (3);";
        let connection = &mut connection();
        connection
            .batch_execute("CREATE TABLE batch_records(value INTEGER UNIQUE)")
            .unwrap();
        let events = record_query_events(connection);

        let result = connection.batch_execute(&format!(
            "INSERT INTO batch_records VALUES (1);\n  {MISSING}"
        ));
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("no such table: missing".into())
        );
        assert_eq!(
            take_query_events(&events),
            [
                start("INSERT INTO batch_records VALUES (1);"),
                finish("INSERT INTO batch_records VALUES (1);", None),
                start(MISSING),
                finish(MISSING, Some("no such table: missing")),
            ]
        );

        let result = connection.batch_execute(BROKEN);
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("near \"FROM\": syntax error".into())
        );
        assert_eq!(
            take_query_events(&events),
            [
                start(BROKEN),
                finish(BROKEN, Some("near \"FROM\": syntax error"))
            ]
        );
        assert_eq!(batch_values(connection), [1]);
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // reads the error message allocated by the native library
    fn batch_execute_stops_after_an_implicit_rollback() {
        let connection = &mut connection();
        connection
            .batch_execute(
                "CREATE TABLE batch_records(value INTEGER UNIQUE ON CONFLICT ROLLBACK);
                 INSERT INTO batch_records VALUES (1);",
            )
            .unwrap();
        let events = record_query_events(connection);

        let result = connection.transaction(|connection| {
            connection.batch_execute(
                "INSERT INTO batch_records VALUES (2);\
                 INSERT INTO batch_records VALUES (1);\
                 INSERT INTO batch_records VALUES (3);",
            )
        });
        assert!(
            matches!(
                result,
                Err(Error::DatabaseError(DatabaseErrorKind::UniqueViolation, _))
            ),
            "{result:?}"
        );
        assert_eq!(
            take_query_events(&events),
            [
                start("BEGIN"),
                finish("BEGIN", None),
                start("INSERT INTO batch_records VALUES (2);"),
                finish("INSERT INTO batch_records VALUES (2);", None),
                start("INSERT INTO batch_records VALUES (1);"),
                finish(
                    "INSERT INTO batch_records VALUES (1);",
                    Some("UNIQUE constraint failed: batch_records.value")
                ),
            ]
        );
        assert!(!connection.in_transaction());
        assert_eq!(
            Ok(None),
            <AnsiTransactionManager as TransactionManager<SqliteConnection>>::transaction_manager_status_mut(
                connection
            )
            .transaction_depth()
        );
        assert_eq!(batch_values(connection), [1]);
    }

    #[diesel_test_helper::test]
    fn is_broken_with_an_open_transaction_unless_it_is_a_test_transaction() {
        fn is_broken(connection: &mut SqliteConnection) -> bool {
            AnsiTransactionManager::is_broken_transaction_manager(connection)
        }

        let connection = &mut connection();
        assert!(!is_broken(connection));

        connection.batch_execute("BEGIN").unwrap();
        assert!(is_broken(connection));
        connection.batch_execute("COMMIT").unwrap();
        assert!(!is_broken(connection));

        connection.batch_execute("SAVEPOINT outer_sp").unwrap();
        assert!(is_broken(connection));
        connection.batch_execute("RELEASE outer_sp").unwrap();
        assert!(!is_broken(connection));

        connection.begin_test_transaction().unwrap();
        assert!(!is_broken(connection));
        connection.batch_execute("SAVEPOINT inner_sp").unwrap();
        assert!(!is_broken(connection));
    }

    #[diesel_test_helper::test]
    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[allow(unsafe_code)]
    fn with_raw_connection_can_execute_raw_sql() {
        let connection = &mut connection();

        // Create a table using Diesel first
        crate::sql_query("CREATE TABLE raw_test (id INTEGER PRIMARY KEY, name TEXT)")
            .execute(connection)
            .unwrap();

        // SAFETY: We execute a simple INSERT via raw SQLite API.
        // This modifies the database but in a way compatible with Diesel.
        let result = unsafe {
            connection.with_raw_connection(|raw_conn| {
                let sql = c"INSERT INTO raw_test (name) VALUES ('from_raw')";
                let mut err_msg: *mut libc::c_char = core::ptr::null_mut();
                let rc = ffi::sqlite3_exec(
                    raw_conn,
                    sql.as_ptr(),
                    None,
                    core::ptr::null_mut(),
                    &mut err_msg,
                );
                if rc != ffi::SQLITE_OK && !err_msg.is_null() {
                    ffi::sqlite3_free(err_msg as *mut libc::c_void);
                }
                rc
            })
        };

        assert_eq!(result, ffi::SQLITE_OK, "Raw SQL execution should succeed");

        // Verify the insert worked using Diesel
        let count: i64 = sql::<crate::sql_types::BigInt>("SELECT COUNT(*) FROM raw_test")
            .get_result(connection)
            .unwrap();
        assert_eq!(count, 1);

        let name: String = sql::<Text>("SELECT name FROM raw_test WHERE id = 1")
            .get_result(connection)
            .unwrap();
        assert_eq!(name, "from_raw");
    }

    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    fn with_raw_connection_works_within_transaction() {
        let connection = &mut connection();

        crate::sql_query("CREATE TABLE txn_test (id INTEGER PRIMARY KEY, value INTEGER)")
            .execute(connection)
            .unwrap();

        connection
            .transaction::<_, crate::result::Error, _>(|conn| {
                crate::sql_query("INSERT INTO txn_test (value) VALUES (42)")
                    .execute(conn)
                    .unwrap();

                // SAFETY: We only read the autocommit status inside a transaction.
                let autocommit = unsafe {
                    conn.with_raw_connection(|raw_conn| ffi::sqlite3_get_autocommit(raw_conn))
                };

                // Inside a transaction, autocommit should be disabled (returns 0)
                assert_eq!(
                    autocommit, 0,
                    "Autocommit should be disabled inside transaction"
                );

                Ok(())
            })
            .unwrap();

        // After transaction commits, autocommit should be re-enabled
        let autocommit = unsafe {
            connection.with_raw_connection(|raw_conn| ffi::sqlite3_get_autocommit(raw_conn))
        };
        assert_ne!(
            autocommit, 0,
            "Autocommit should be enabled after transaction"
        );
    }

    #[diesel_test_helper::test]
    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[allow(unsafe_code)]
    fn with_raw_connection_can_read_database_filename() {
        let connection = &mut connection();

        // SAFETY: We only read the database filename, which is a read-only operation.
        let filename = unsafe {
            connection.with_raw_connection(|raw_conn| {
                let db_name = c"main";
                let filename_ptr = ffi::sqlite3_db_filename(raw_conn, db_name.as_ptr());
                if filename_ptr.is_null() {
                    None
                } else {
                    // For :memory: databases, this might return empty string or special value
                    let cstr = core::ffi::CStr::from_ptr(filename_ptr);
                    Some(cstr.to_string_lossy().into_owned())
                }
            })
        };

        // For in-memory databases, sqlite3_db_filename returns a non-null pointer
        // to an empty string
        assert_eq!(
            filename,
            Some(String::new()),
            "In-memory database filename should be an empty string"
        );
    }

    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    fn with_raw_connection_changes_count() {
        let connection = &mut connection();

        crate::sql_query("CREATE TABLE changes_test (id INTEGER PRIMARY KEY, value INTEGER)")
            .execute(connection)
            .unwrap();

        crate::sql_query("INSERT INTO changes_test (value) VALUES (1), (2), (3)")
            .execute(connection)
            .unwrap();

        // Update all rows using raw connection
        let changes = unsafe {
            connection.with_raw_connection(|raw_conn| {
                let sql = c"UPDATE changes_test SET value = value + 10";
                let mut err_msg: *mut libc::c_char = core::ptr::null_mut();
                let rc = ffi::sqlite3_exec(
                    raw_conn,
                    sql.as_ptr(),
                    None,
                    core::ptr::null_mut(),
                    &mut err_msg,
                );
                if rc != ffi::SQLITE_OK && !err_msg.is_null() {
                    ffi::sqlite3_free(err_msg as *mut libc::c_void);
                    return -1;
                }
                ffi::sqlite3_changes(raw_conn)
            })
        };

        assert_eq!(changes, 3, "Should have updated 3 rows");

        // Verify the updates using Diesel
        let values: Vec<i32> = sql::<Integer>("SELECT value FROM changes_test ORDER BY id")
            .load(connection)
            .unwrap();
        assert_eq!(values, vec![11, 12, 13]);
    }

    // catch_unwind is not available in WASM (panic = "abort")
    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    fn with_raw_connection_recovers_after_panic() {
        let connection = &mut connection();

        crate::sql_query("CREATE TABLE panic_test (id INTEGER PRIMARY KEY, value TEXT)")
            .execute(connection)
            .unwrap();

        // Panic inside the callback
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            connection.with_raw_connection(|_raw_conn| {
                panic!("intentional panic inside with_raw_connection");
            })
        }));
        assert!(result.is_err(), "Should have caught the panic");

        // Connection should still be usable after the panic
        crate::sql_query("INSERT INTO panic_test (value) VALUES ('after_panic')")
            .execute(connection)
            .unwrap();

        let count: i64 = sql::<crate::sql_types::BigInt>("SELECT COUNT(*) FROM panic_test")
            .get_result(connection)
            .unwrap();
        assert_eq!(count, 1, "Connection should work after panic in callback");
    }

    // Filesystem access is not available in WASM
    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    fn with_raw_connection_can_read_file_database_filename() {
        let dir = std::env::temp_dir().join("diesel_test_filename.db");
        let db_path = dir.to_str().unwrap();

        // Clean up from any previous run
        let _ = std::fs::remove_file(db_path);

        let connection = &mut SqliteConnection::establish(db_path).unwrap();

        // SAFETY: We only read the database filename, which is a read-only operation.
        let filename = unsafe {
            connection.with_raw_connection(|raw_conn| {
                let db_name = c"main";
                let filename_ptr = ffi::sqlite3_db_filename(raw_conn, db_name.as_ptr());
                if filename_ptr.is_null() {
                    None
                } else {
                    let cstr = core::ffi::CStr::from_ptr(filename_ptr);
                    Some(cstr.to_string_lossy().into_owned())
                }
            })
        };

        let filename = filename.expect("File-based database should have a filename");
        assert!(
            filename.contains("diesel_test_filename.db"),
            "Filename should contain the database name, got: {filename}"
        );

        // Clean up
        let _ = std::fs::remove_file(db_path);
    }

    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[diesel_test_helper::test]
    fn database_serializes_and_deserializes_successfully() {
        let expected_users = vec![
            (
                1,
                "John Doe".to_string(),
                "john.doe@example.com".to_string(),
            ),
            (
                2,
                "Jane Doe".to_string(),
                "jane.doe@example.com".to_string(),
            ),
        ];

        let conn1 = &mut connection();
        let _ =
            crate::sql_query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, email TEXT)")
                .execute(conn1);
        let _ = crate::sql_query("INSERT INTO users (name, email) VALUES ('John Doe', 'john.doe@example.com'), ('Jane Doe', 'jane.doe@example.com')")
            .execute(conn1);

        for _i in 0..2 {
            let serialized_database = conn1.serialize_database_to_buffer();
            let conn2 = &mut connection();
            conn2
                .deserialize_readonly_database_from_buffer(
                    serialized_database.try_as_slice().unwrap(),
                )
                .unwrap();

            let query =
                sql::<(Integer, Text, Text)>("SELECT id, name, email FROM users ORDER BY id");
            let actual_users = query.load::<(i32, String, String)>(conn2).unwrap();

            assert_eq!(expected_users, actual_users);
            // drop the database here
            // and requery the database to make sure the database owns
            // required data
            std::mem::drop(serialized_database);
            let query =
                sql::<(Integer, Text, Text)>("SELECT id, name, email FROM users ORDER BY id");
            let actual_users = query.load::<(i32, String, String)>(conn2).unwrap();

            assert_eq!(expected_users, actual_users);
        }
    }

    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[diesel_test_helper::test]
    fn database_deserialize_random_bytes() {
        let buffer = vec![0, 1, 2, 3, 4];
        let conn = &mut SqliteConnection::establish(":memory:").unwrap();

        conn.deserialize_readonly_database_from_buffer(&buffer)
            .unwrap();

        let r = sql::<Integer>("SELECT id FROM users").load::<i32>(conn);

        assert!(r.is_err());
        assert_eq!(format_error(&r.unwrap_err()), "file is not a database");

        let conn = &mut SqliteConnection::establish(":memory:").unwrap();

        let _ =
            crate::sql_query("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, email TEXT)")
                .execute(conn);
        let _ = crate::sql_query("INSERT INTO users (name, email) VALUES ('John Doe', 'john.doe@example.com'), ('Jane Doe', 'jane.doe@example.com')")
            .execute(conn);

        let db = conn.serialize_database_to_buffer();
        // only get a valid header, but append garbage
        let mut bad_buffer = db[..100].to_vec();
        bad_buffer.extend(b"whatever");
        conn.deserialize_readonly_database_from_buffer(&bad_buffer)
            .unwrap();

        let r = sql::<Integer>("SELECT id FROM users").load::<i32>(conn);

        assert!(r.is_err());
        assert_eq!(
            format_error(&r.unwrap_err()),
            "database disk image is malformed"
        );

        // only get a valid header, but append garbage
        let mut size_fitting_bad_buffer = db[..100].to_vec();
        size_fitting_bad_buffer.extend(
            core::iter::repeat(b"abcdefghij")
                .flatten()
                .take(db.len() - 100),
        );
        let r = conn.deserialize_readonly_database_from_buffer(&size_fitting_bad_buffer);

        assert!(r.is_err());
        assert_eq!(
            format_error(&r.unwrap_err()),
            "database disk image is malformed"
        );
    }

    #[diesel_test_helper::test]
    fn database_serializes_empty_deserialized_database() {
        let conn = &mut SqliteConnection::establish(":memory:").unwrap();
        conn.deserialize_readonly_database_from_buffer(&[]).unwrap();

        let serialized = conn.serialize_database_to_buffer();

        assert!(serialized.is_empty());
        assert!(serialized.try_as_slice().unwrap().is_empty());
    }

    #[cfg(not(any(all(target_family = "wasm", target_os = "unknown"), miri)))]
    #[diesel_test_helper::test]
    fn database_serialize_reports_a_locked_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serialize.db");
        let path = path.to_str().unwrap();
        let conn = &mut SqliteConnection::establish(path).unwrap();
        conn.batch_execute("CREATE TABLE serialize_notes (id INTEGER PRIMARY KEY)")
            .unwrap();

        // A second connection holds an exclusive lock (rollback journal mode).
        let other = &mut SqliteConnection::establish(path).unwrap();
        other.batch_execute("BEGIN EXCLUSIVE").unwrap();

        let serialized = conn.serialize_database_to_buffer();
        let error = serialized.try_as_slice().unwrap_err();

        assert_eq!(format_error(&error), "database is locked");
        let crate::result::Error::DatabaseError(_, info) = &error else {
            panic!("expected a database error, got {error:?}");
        };
        assert_eq!(info.native_code(), Some(ffi::SQLITE_BUSY));

        #[cfg(feature = "std")]
        {
            let payload = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                core::hint::black_box(serialized.len());
            }))
            .expect_err("accessing a failed serialization did not panic");
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or_default();
            assert_eq!(
                message,
                "Cannot access the serialized database: database is locked"
            );
        }
    }

    #[cfg(all(
        feature = "std",
        not(all(target_family = "wasm", target_os = "unknown")),
        // These tests read memory allocated by the native library or rely on
        // native code invoking a panic hook, neither of which is supported when
        // running under miri with a native libsqlite3 (`-Zmiri-native-lib`).
        not(miri)
    ))]
    #[allow(unsafe_code)]
    mod sqlite_serialize_oom {
        use super::super::oom_test_support::{panic_message, run_in_child, with_heap_limit};
        use super::super::{SerializedDatabase, ffi};
        use crate::connection::{Connection, SimpleConnection};
        use crate::sqlite::SqliteConnection;
        use crate::test_helpers::format_error;

        const MIN_DATABASE_BYTES: i64 = 1_048_576;

        // 64 KiB covers statement setup but cannot hold the 1 MiB serialization,
        // pinning the failure to output allocation after SQLite reports its size.
        fn with_failing_serialize<R>(f: impl FnOnce() -> R) -> R {
            with_heap_limit(65_536, f)
        }

        #[test]
        fn sqlite_serialize_oom_is_contained() {
            run_in_child(|| {
                let mut conn = large_database();

                let (baseline_size, baseline) = serialize_direct(&conn);
                assert!(
                    baseline_size >= MIN_DATABASE_BYTES,
                    "the serialized database is smaller than 1 MiB"
                );
                assert!(
                    !baseline.is_null(),
                    "SQLite refused to serialize a valid database"
                );
                // SAFETY: `sqlite3_serialize` returned this buffer and no wrapper owns it.
                unsafe { ffi::sqlite3_free(baseline as _) };

                let (reported_size, data) = with_failing_serialize(|| serialize_direct(&conn));
                if !data.is_null() {
                    // SAFETY: `sqlite3_serialize` returned this buffer and no wrapper owns it.
                    unsafe { ffi::sqlite3_free(data as _) };
                }
                assert!(
                    data.is_null(),
                    "SQLite did not fail the output allocation of the serialization"
                );
                // SQLite reports the required size before attempting output allocation.
                assert!(
                    reported_size >= MIN_DATABASE_BYTES,
                    "SQLite reported a serialization size of {reported_size} with a null buffer"
                );

                let serialized: SerializedDatabase =
                    with_failing_serialize(|| conn.serialize_database_to_buffer());
                let error = serialized
                    .try_as_slice()
                    .expect_err("the failed output allocation must surface as an error");
                assert_eq!(format_error(&error), "out of memory");

                let payload = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                    core::hint::black_box(serialized[0]);
                }))
                .expect_err("the serialized database access did not panic");
                let message = panic_message(&*payload);
                assert!(
                    message.contains("Cannot access the serialized database: out of memory"),
                    "SQLite serialization allocation failure surfaced as `{message}` instead \
                     of a caught allocation panic"
                );
            });
        }

        fn large_database() -> SqliteConnection {
            let mut conn = SqliteConnection::establish(":memory:").unwrap();
            conn.batch_execute(&format!(
                "CREATE TABLE blobs (id INTEGER PRIMARY KEY, payload BLOB);
                 INSERT INTO blobs (payload) VALUES (zeroblob({MIN_DATABASE_BYTES}));"
            ))
            .unwrap();
            conn
        }

        fn serialize_direct(conn: &SqliteConnection) -> (ffi::sqlite3_int64, *mut u8) {
            // SAFETY: The connection is live, a null schema selects `main`, and `size` is a writable out-parameter.
            unsafe {
                let mut size: ffi::sqlite3_int64 = 0;
                let data = ffi::sqlite3_serialize(
                    conn.raw_connection.internal_connection.as_ptr(),
                    core::ptr::null(),
                    &mut size as *mut _,
                    0,
                );
                (size, data)
            }
        }
    }

    #[cfg(all(
        feature = "std",
        not(all(target_family = "wasm", target_os = "unknown")),
        not(miri)
    ))]
    mod diesel_manage_updated_at_errors {
        use super::super::oom_test_support::run_in_child;
        use crate::connection::{Connection, SimpleConnection};
        use crate::query_dsl::RunQueryDsl;
        use crate::sqlite::{AuthorizerContext, AuthorizerDecision, SqliteConnection};
        use crate::test_helpers::format_error;

        #[track_caller]
        fn assert_no_panic_output(stderr: &str, table_name: &str) {
            assert!(
                !stderr.contains("panicked") && !stderr.contains(table_name),
                "diesel_manage_updated_at reached the panic hook\nstderr:\n{stderr}"
            );
        }

        #[test]
        fn missing_table_returns_error_without_panicking() {
            let stderr = run_in_child(|| {
                let mut conn = SqliteConnection::establish(":memory:").unwrap();
                let error = conn
                    .batch_execute("SELECT diesel_manage_updated_at('synthetic_key_7c91a2')")
                    .unwrap_err();
                assert_eq!(
                    format_error(&error),
                    "no such table: main.synthetic_key_7c91a2"
                );
            });
            assert_no_panic_output(&stderr, "synthetic_key_7c91a2");
        }

        #[test]
        fn denied_trigger_returns_error_without_panicking() {
            let stderr = run_in_child(|| {
                let mut conn = SqliteConnection::establish(":memory:").unwrap();
                conn.batch_execute("CREATE TABLE guarded_7c91a2 (id INTEGER, updated_at TEXT)")
                    .unwrap();
                conn.on_authorize(|ctx| match ctx {
                    AuthorizerContext::CreateTrigger(_) => AuthorizerDecision::Deny,
                    _ => AuthorizerDecision::Allow,
                });
                let error = conn
                    .batch_execute("SELECT diesel_manage_updated_at('guarded_7c91a2')")
                    .unwrap_err();
                assert_eq!(format_error(&error), "not authorized");

                conn.remove_authorizer();
                let triggers: i64 = crate::dsl::sql::<crate::sql_types::BigInt>(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                )
                .get_result(&mut conn)
                .unwrap();
                assert_eq!(triggers, 0);
            });
            assert_no_panic_output(&stderr, "guarded_7c91a2");
        }

        #[test]
        fn failed_step_returns_error_without_panicking() {
            let stderr = run_in_child(|| {
                let mut conn = SqliteConnection::establish(":memory:").unwrap();
                conn.batch_execute(
                    "CREATE TABLE readonly_7c91a2 (id INTEGER, updated_at TEXT);
                     PRAGMA query_only = ON;",
                )
                .unwrap();
                let error = conn
                    .batch_execute("SELECT diesel_manage_updated_at('readonly_7c91a2')")
                    .unwrap_err();
                assert_eq!(format_error(&error), "attempt to write a readonly database");
            });
            assert_no_panic_output(&stderr, "readonly_7c91a2");
        }
    }

    #[cfg(not(miri))]
    #[diesel_test_helper::test]
    fn diesel_manage_updated_at_does_not_execute_its_argument() {
        let connection = &mut SqliteConnection::establish(":memory:").unwrap();
        connection
            .batch_execute(
                "CREATE TABLE t (id INTEGER PRIMARY KEY, updated_at TEXT);
                 CREATE TABLE victims (id INTEGER PRIMARY KEY);",
            )
            .unwrap();
        let payload = "t AFTER UPDATE ON t BEGIN SELECT 1; END; DROP TABLE victims; --";

        let result = sql::<Integer>("SELECT diesel_manage_updated_at(")
            .bind::<Text, _>(payload)
            .sql(")")
            .get_result::<i32>(connection);

        let schema = sql::<Text>("SELECT group_concat(name, ',') FROM sqlite_master")
            .get_result::<String>(connection)
            .unwrap();
        assert_eq!(schema, "t,victims");
        assert_eq!(
            result.map_err(|e| format_error(&e)),
            Err(format!("no such table: main.{payload}"))
        );
    }

    #[cfg(not(miri))]
    #[diesel_test_helper::test]
    fn diesel_manage_updated_at_quotes_the_table_name() {
        let connection = &mut SqliteConnection::establish(":memory:").unwrap();
        let names = ["users", "select", "odd \"name\"", "a b", "a_b"];
        for name in names {
            let quoted = name.replace('"', "\"\"");
            connection
                .batch_execute(&format!(
                    "CREATE TABLE \"{quoted}\" (id INTEGER PRIMARY KEY, updated_at TEXT);
                     INSERT INTO \"{quoted}\" (id) VALUES (1);"
                ))
                .unwrap();
            sql::<Integer>("SELECT diesel_manage_updated_at(")
                .bind::<Text, _>(name)
                .sql(")")
                .get_result::<i32>(connection)
                .unwrap();
            connection
                .batch_execute(&format!("UPDATE \"{quoted}\" SET id = 2"))
                .unwrap();
            let updated = sql::<Integer>(&format!(
                "SELECT COUNT(*) FROM \"{quoted}\" WHERE updated_at IS NOT NULL"
            ))
            .get_result::<i32>(connection)
            .unwrap();
            assert_eq!(updated, 1, "table {name}");
        }

        let triggers =
            sql::<Text>("SELECT name FROM sqlite_master WHERE type = 'trigger' ORDER BY rowid")
                .load::<String>(connection)
                .unwrap();
        let expected = names.map(|name| format!("__diesel_manage_updated_at_{name}"));
        assert_eq!(triggers, expected);
    }

    // regression test for https://github.com/diesel-rs/diesel/issues/3425
    #[diesel_test_helper::test]
    fn test_correct_serialization_of_owned_strings() {
        use crate::prelude::*;

        #[derive(Debug, crate::expression::AsExpression)]
        #[diesel(sql_type = diesel::sql_types::Text)]
        struct CustomWrapper(String);

        impl crate::serialize::ToSql<Text, Sqlite> for CustomWrapper {
            fn to_sql<'b>(
                &'b self,
                out: &mut crate::serialize::Output<'b, '_, Sqlite>,
            ) -> crate::serialize::Result {
                out.set_value(self.0.to_string());
                Ok(crate::serialize::IsNull::No)
            }
        }

        let connection = &mut connection();

        let res = crate::select(
            CustomWrapper("".into())
                .into_sql::<crate::sql_types::Text>()
                .nullable(),
        )
        .get_result::<Option<String>>(connection)
        .unwrap();
        assert_eq!(res, Some(String::new()));
    }

    #[diesel_test_helper::test]
    fn test_correct_serialization_of_owned_bytes() {
        use crate::prelude::*;

        #[derive(Debug, crate::expression::AsExpression)]
        #[diesel(sql_type = diesel::sql_types::Binary)]
        struct CustomWrapper(Vec<u8>);

        impl crate::serialize::ToSql<crate::sql_types::Binary, Sqlite> for CustomWrapper {
            fn to_sql<'b>(
                &'b self,
                out: &mut crate::serialize::Output<'b, '_, Sqlite>,
            ) -> crate::serialize::Result {
                out.set_value(self.0.clone());
                Ok(crate::serialize::IsNull::No)
            }
        }

        let connection = &mut connection();

        let res = crate::select(
            CustomWrapper(Vec::new())
                .into_sql::<crate::sql_types::Binary>()
                .nullable(),
        )
        .get_result::<Option<Vec<u8>>>(connection)
        .unwrap();
        assert_eq!(res, Some(Vec::new()));
    }

    #[diesel_test_helper::test]
    fn correctly_handle_empty_query() {
        let check_empty_query_error = |r: crate::QueryResult<usize>| {
            assert!(r.is_err());
            let err = r.unwrap_err();
            assert!(
                matches!(err, crate::result::Error::QueryBuilderError(ref b) if b.is::<crate::result::EmptyQuery>()),
                "Expected a query builder error, but got {err}"
            );
        };
        let connection = &mut SqliteConnection::establish(":memory:").unwrap();
        check_empty_query_error(crate::sql_query("").execute(connection));
        check_empty_query_error(crate::sql_query("   ").execute(connection));
        check_empty_query_error(crate::sql_query("\n\t").execute(connection));
        check_empty_query_error(crate::sql_query("-- SELECT 1;").execute(connection));
    }

    #[diesel_test_helper::test]
    fn last_insert_rowid_returns_none_on_fresh_connection() {
        let conn = &mut connection();
        assert_eq!(conn.last_insert_rowid(), None);
    }

    #[diesel_test_helper::test]
    fn last_insert_rowid_returns_rowid_after_insert() {
        let conn = &mut connection();
        crate::sql_query("CREATE TABLE li_test (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
            .execute(conn)
            .unwrap();

        crate::sql_query("INSERT INTO li_test (val) VALUES ('a')")
            .execute(conn)
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(1));

        crate::sql_query("INSERT INTO li_test (val) VALUES ('b')")
            .execute(conn)
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(2));
    }

    // Registers a callback that is invoked by the native library, or reads memory
    // allocated by it, which is not supported when running under miri with a native
    // libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[diesel_test_helper::test]
    fn last_insert_rowid_unchanged_after_failed_insert() {
        let conn = &mut connection();
        crate::sql_query(
            "CREATE TABLE li_test2 (id INTEGER PRIMARY KEY, val TEXT NOT NULL UNIQUE)",
        )
        .execute(conn)
        .unwrap();

        crate::sql_query("INSERT INTO li_test2 (val) VALUES ('a')")
            .execute(conn)
            .unwrap();
        let rowid = conn.last_insert_rowid();
        assert_eq!(rowid, NonZeroI64::new(1));

        // This should fail due to UNIQUE constraint
        let result = crate::sql_query("INSERT INTO li_test2 (val) VALUES ('a')").execute(conn);
        assert!(result.is_err());

        // rowid should be unchanged
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(1));
    }

    #[diesel_test_helper::test]
    fn last_insert_rowid_with_explicit_rowid() {
        let conn = &mut connection();
        crate::sql_query("CREATE TABLE li_test3 (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
            .execute(conn)
            .unwrap();

        crate::sql_query("INSERT INTO li_test3 (id, val) VALUES (42, 'a')")
            .execute(conn)
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(42));
    }

    #[diesel_test_helper::test]
    fn last_insert_rowid_unchanged_after_delete_and_update() {
        let conn = &mut connection();
        crate::sql_query("CREATE TABLE li_test4 (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
            .execute(conn)
            .unwrap();

        crate::sql_query("INSERT INTO li_test4 (val) VALUES ('a')")
            .execute(conn)
            .unwrap();
        let rowid = conn.last_insert_rowid();
        assert_eq!(rowid, NonZeroI64::new(1));

        crate::sql_query("UPDATE li_test4 SET val = 'b' WHERE id = 1")
            .execute(conn)
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(1));

        crate::sql_query("DELETE FROM li_test4 WHERE id = 1")
            .execute(conn)
            .unwrap();
        assert_eq!(conn.last_insert_rowid(), NonZeroI64::new(1));
    }

    // Reads the statement status through the native library.
    #[cfg(not(miri))] // ffi call
    #[diesel_test_helper::test]
    #[allow(unsafe_code)]
    fn cached_statement_with_limit_bind_is_not_reprepared() {
        diesel::table! {
            reprepare_test (id) {
                id -> Integer,
                value -> Integer,
            }
        }

        // SQLite 3.48.0 to 3.54.0 prepare a statement again each time a new
        // value is bound to `LIMIT ?`. Diesel cannot prevent that.
        // SAFETY: `sqlite3_libversion_number` has no preconditions.
        let version = unsafe { ffi::sqlite3_libversion_number() };
        if (3_048_000..3_054_001).contains(&version) {
            return;
        }

        let conn = &mut connection();
        conn.batch_execute(
            "CREATE TABLE reprepare_test (id INTEGER PRIMARY KEY, value INTEGER NOT NULL);
             INSERT INTO reprepare_test VALUES (1, 10), (2, 20), (3, 30);",
        )
        .unwrap();

        // `first()` binds the limit as a parameter: `... WHERE id = ? LIMIT ?`
        let run_first = |conn: &mut SqliteConnection| {
            let row: (i32, i32) = reprepare_test::table.find(2).first(conn).unwrap();
            assert_eq!(row, (2, 20));
        };
        // Sums the reprepare counters of all statements of the connection.
        // If `reset` is true, it also sets the counters to zero.
        let reprepares = |conn: &mut SqliteConnection, reset: bool| {
            let db = conn.raw_connection.internal_connection.as_ptr();
            let mut count = 0;
            // SAFETY: `db` is a live connection. `sqlite3_next_stmt` returns
            // the statements of that connection, which stay alive while `conn` does.
            unsafe {
                let mut stmt = ffi::sqlite3_next_stmt(db, core::ptr::null_mut());
                while !stmt.is_null() {
                    count += ffi::sqlite3_stmt_status(
                        stmt,
                        ffi::SQLITE_STMTSTATUS_REPREPARE,
                        reset.into(),
                    );
                    stmt = ffi::sqlite3_next_stmt(db, stmt);
                }
            }
            count
        };

        // The first execution prepares and caches the statement. SQLite can
        // prepare it again when the first values are bound.
        run_first(conn);
        reprepares(conn, true);

        for _ in 0..10 {
            run_first(conn);
        }
        assert_eq!(
            reprepares(conn, false),
            0,
            "the cached statement was prepared again"
        );
    }

    #[diesel_test_helper::test]
    fn test_injection() {
        diesel::table! {
            #[sql_name = "quote'table"]
            quote_table (id) {
                id -> Nullable<Integer>,
                name -> Nullable<Text>,
            }
        }

        let mut conn = SqliteConnection::establish(":memory:").unwrap();

        conn.batch_execute("CREATE TABLE \"quote'table\" (id INTEGER PRIMARY KEY, name TEXT);")
            .unwrap();

        diesel::insert_into(quote_table::table)
            .values((quote_table::id.eq(1), quote_table::name.eq("Jane")))
            .execute(&mut conn)
            .unwrap();

        if cfg!(not(miri)) {
            // string access over ffi
            let data = quote_table::table
                .load::<(Option<i32>, Option<String>)>(&mut conn)
                .unwrap();
            assert_eq!(data, [(Some(1), Some("Jane".to_owned()))]);
        }
    }

    #[crate::declare_sql_function]
    extern "SQL" {
        fn sqlite_version() -> Text;
    }

    #[diesel_test_helper::test]
    #[cfg(not(miri))] // string access over ffi
    fn version_matches_sqlite_version() {
        let conn = &mut connection();
        let reported = crate::select(sqlite_version())
            .get_result::<String>(conn)
            .unwrap();
        assert_eq!(conn.version().to_string(), reported);
    }

    #[cfg(all(
        feature = "std",
        not(all(target_family = "wasm", target_os = "unknown")),
        // runs processes
        not(miri)
    ))]
    #[diesel_test_helper::test]
    fn deserialize_in_auto_extension_keeps_buffer_alive() {
        use super::oom_test_support::run_in_child;

        run_in_child(|| {
            use std::sync::OnceLock;
            #[allow(unsafe_code, reason = "Test code")]
            fn load_image(conn: &mut BorrowedSqliteConnection) -> QueryResult<()> {
                // `conn` is a borrowed connection; its `serialized_data` is dropped
                // when this callback returns, but SQLite keeps using the buffer.
                unsafe {
                    conn.inner_mut()
                        .deserialize_readonly_database_from_buffer(IMAGE.get().unwrap())
                }
            }

            static IMAGE: OnceLock<Vec<u8>> = OnceLock::new();

            let mut src = SqliteConnection::establish(":memory:").unwrap();
            src.batch_execute("CREATE TABLE t(x TEXT); INSERT INTO t VALUES ('hello');")
                .unwrap();
            let image = src
                .serialize_database_to_buffer()
                .try_as_slice()
                .unwrap()
                .to_vec();
            IMAGE.set(image).unwrap();

            crate::sqlite::register_auto_extension(load_image).unwrap();
            let mut conn = SqliteConnection::establish(":memory:").unwrap();
            crate::sqlite::reset_auto_extension();

            let rows: QueryResult<Vec<String>> = sql::<Text>("SELECT x FROM t").load(&mut conn);
            assert_eq!(rows.unwrap(), vec!["hello".to_string()]);
        });
    }
}
