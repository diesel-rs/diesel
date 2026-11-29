#![allow(unsafe_code)] // fii code
use super::bind_collector::{SqliteBindCollector, SqliteBindValueRef};
use super::error_information::SqliteErrorInformation;
use super::raw::RawConnection;
use super::sqlite_value::OwnedSqliteValue;
use crate::connection::statement_cache::{MaybeCached, PrepareForCache, PreparedStatement};
use crate::connection::{AnsiTransactionManager, Instrumentation};
use crate::query_builder::{QueryFragment, QueryId};
use crate::result::Error::DatabaseError;
use crate::result::*;
use crate::sqlite::{Sqlite, SqliteType};
use alloc::boxed::Box;
use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::OnceCell;
use core::ffi as libc;
use core::ffi::CStr;
use core::ptr::{self, NonNull};
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use libsqlite3_sys as ffi;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
use sqlite_wasm_rs as ffi;

pub(super) struct Statement {
    inner_statement: NonNull<ffi::sqlite3_stmt>,
    // If this is `false`, no parameter of `inner_statement` holds a pointer
    // that sqlite reads without a copy (`SQLITE_STATIC`).
    //
    // `BoundStatement::bind` sets this to `true` before it binds any value.
    // Only `BoundStatement::drop` sets it back to `false`, after it bound
    // `NULL` to each parameter that holds such a pointer.
    // If a `BoundStatement` is leaked, its `Drop` impl does not run and this
    // stays `true`. Then the next `BoundStatement::bind` clears all bindings
    // before it binds new values.
    //
    // Only code in this module binds values, so this invariant
    // can be checked in this module alone.
    may_hold_static_binds: bool,
}

// This relies on the invariant that RawConnection or Statement are never
// leaked. If a reference to one of those was held on a different thread, this
// would not be thread safe.
#[allow(unsafe_code)]
unsafe impl Send for Statement {}

impl PreparedStatement for Statement {
    fn parameter_count(&self) -> u64 {
        // SAFETY: inner_statement is a valid sqlite3_stmt pointer to a non-deallocated statement
        unsafe {
            ffi::sqlite3_bind_parameter_count(self.inner_statement.as_ptr())
                .try_into()
                .unwrap_or(0)
        }
    }
}

impl Statement {
    pub(super) fn prepare(
        raw_connection: &RawConnection,
        sql: &str,
        is_cached: PrepareForCache,
        _: &[SqliteType],
    ) -> QueryResult<Self> {
        let mut stmt = ptr::null_mut();
        let mut unused_portion = ptr::null();
        let n_byte = sql
            .len()
            .try_into()
            .map_err(|e| Error::SerializationError(Box::new(e)))?;
        // the cast for `ffi::SQLITE_PREPARE_PERSISTENT` is required for old libsqlite3-sys versions
        #[allow(clippy::unnecessary_cast)]
        let prepare_result = unsafe {
            ffi::sqlite3_prepare_v3(
                raw_connection.internal_connection.as_ptr(),
                CString::new(sql)?.as_ptr(),
                n_byte,
                if matches!(is_cached, PrepareForCache::Yes { counter: _ }) {
                    ffi::SQLITE_PREPARE_PERSISTENT as u32
                } else {
                    0
                },
                &mut stmt,
                &mut unused_portion,
            )
        };

        ensure_sqlite_ok(prepare_result, raw_connection.internal_connection.as_ptr())?;

        // sqlite3_prepare_v3 returns a null pointer for empty statements. This includes
        // empty or only whitespace strings or any other non-op query string like a comment
        let inner_statement = NonNull::new(stmt).ok_or_else(|| {
            crate::result::Error::QueryBuilderError(Box::new(crate::result::EmptyQuery))
        })?;
        Ok(Statement {
            inner_statement,
            may_hold_static_binds: false,
        })
    }

    // The caller of this function has to ensure that:
    // * Any buffer provided as `SqliteBindValue::BorrowedBinary`, `SqliteBindValue::Binary`
    // `SqliteBindValue::String` or `SqliteBindValue::BorrowedString` is valid
    // till either a new value is bound to the same parameter or the underlying
    // prepared statement is dropped.
    unsafe fn bind(
        &mut self,
        tpe: SqliteType,
        value: SqliteBindValueRef<'_>,
        bind_index: i32,
    ) -> QueryResult<Option<NonNull<[u8]>>> {
        let mut ret_ptr = None;
        let result = match (tpe, value) {
            (_, SqliteBindValueRef::Null) => unsafe {
                ffi::sqlite3_bind_null(self.inner_statement.as_ptr(), bind_index)
            },
            (SqliteType::Binary, SqliteBindValueRef::BorrowedBinary(bytes)) => {
                let n = bytes
                    .len()
                    .try_into()
                    .map_err(|e| Error::SerializationError(Box::new(e)))?;
                unsafe {
                    ffi::sqlite3_bind_blob(
                        self.inner_statement.as_ptr(),
                        bind_index,
                        bytes.as_ptr() as *const libc::c_void,
                        n,
                        ffi::SQLITE_STATIC(),
                    )
                }
            }
            (SqliteType::Binary, SqliteBindValueRef::Binary(mut bytes)) => {
                let len = bytes
                    .len()
                    .try_into()
                    .map_err(|e| Error::SerializationError(Box::new(e)))?;
                // We need a separate pointer here to pass it to sqlite
                // as the returned pointer is a pointer to a dyn sized **slice**
                // and not the pointer to the first element of the slice
                let ptr = bytes.as_mut_ptr();
                ret_ptr = NonNull::new(Box::into_raw(bytes));
                unsafe {
                    ffi::sqlite3_bind_blob(
                        self.inner_statement.as_ptr(),
                        bind_index,
                        ptr as *const libc::c_void,
                        len,
                        ffi::SQLITE_STATIC(),
                    )
                }
            }
            (SqliteType::Text, SqliteBindValueRef::BorrowedString(bytes)) => {
                let len = bytes
                    .len()
                    .try_into()
                    .map_err(|e| Error::SerializationError(Box::new(e)))?;
                unsafe {
                    ffi::sqlite3_bind_text(
                        self.inner_statement.as_ptr(),
                        bind_index,
                        bytes.as_ptr() as *const libc::c_char,
                        len,
                        ffi::SQLITE_STATIC(),
                    )
                }
            }
            (SqliteType::Text, SqliteBindValueRef::String(bytes)) => {
                let mut bytes = Box::<[u8]>::from(bytes);
                let len = bytes
                    .len()
                    .try_into()
                    .map_err(|e| Error::SerializationError(Box::new(e)))?;
                // We need a separate pointer here to pass it to sqlite
                // as the returned pointer is a pointer to a dyn sized **slice**
                // and not the pointer to the first element of the slice
                let ptr = bytes.as_mut_ptr();
                ret_ptr = NonNull::new(Box::into_raw(bytes));
                unsafe {
                    ffi::sqlite3_bind_text(
                        self.inner_statement.as_ptr(),
                        bind_index,
                        ptr as *const libc::c_char,
                        len,
                        ffi::SQLITE_STATIC(),
                    )
                }
            }
            (SqliteType::Float, SqliteBindValueRef::F64(value))
            | (SqliteType::Double, SqliteBindValueRef::F64(value)) => unsafe {
                ffi::sqlite3_bind_double(
                    self.inner_statement.as_ptr(),
                    bind_index,
                    value as libc::c_double,
                )
            },
            (SqliteType::SmallInt, SqliteBindValueRef::I32(value))
            | (SqliteType::Integer, SqliteBindValueRef::I32(value)) => unsafe {
                ffi::sqlite3_bind_int(self.inner_statement.as_ptr(), bind_index, value)
            },
            (SqliteType::Long, SqliteBindValueRef::I64(value)) => unsafe {
                ffi::sqlite3_bind_int64(self.inner_statement.as_ptr(), bind_index, value)
            },
            (t, b) => {
                return Err(Error::SerializationError(
                    alloc::format!("Type mismatch: Expected {t:?}, got {b}").into(),
                ));
            }
        };
        match ensure_sqlite_ok(result, self.raw_connection()) {
            Ok(()) => Ok(ret_ptr),
            Err(e) => {
                if let Some(ptr) = ret_ptr {
                    // This is a `NonNul` ptr so it cannot be null
                    // It points to a slice internally as we did not apply
                    // any cast above.
                    core::mem::drop(unsafe { Box::from_raw(ptr.as_ptr()) })
                }
                Err(e)
            }
        }
    }

    fn reset(&mut self) {
        unsafe { ffi::sqlite3_reset(self.inner_statement.as_ptr()) };
    }

    /// Steps the statement once for its side effects.
    #[cfg(not(miri))]
    pub(super) fn run(&mut self) -> QueryResult<()> {
        // SAFETY: `inner_statement` stays a live prepared statement until `Drop`.
        match unsafe { ffi::sqlite3_step(self.inner_statement.as_ptr()) } {
            ffi::SQLITE_DONE | ffi::SQLITE_ROW => Ok(()),
            _ => {
                let error = last_error(self.raw_connection());
                // Clears the step error so that `Drop` finalizes successfully.
                self.reset();
                Err(error)
            }
        }
    }

    fn clear_bindings(&mut self) {
        unsafe { ffi::sqlite3_clear_bindings(self.inner_statement.as_ptr()) };
    }

    // Brings the statement into a state where new values can be bound.
    //
    // After this call:
    // * the statement is reset, even if a leaked `StatementUse` stepped it
    // * no parameter holds a `SQLITE_STATIC` pointer from an earlier use
    //
    // `sqlite3_clear_bindings` expires each statement that binds a value
    // which the query planner uses (for example `LIMIT ?`), so that
    // sqlite prepares the statement again on the next step. For this reason
    // we call it only if an earlier use did not remove its pointers.
    fn prepare_for_new_binds(&mut self) {
        self.reset();
        if self.may_hold_static_binds {
            self.clear_bindings();
        }
        // Set this before any value is bound, so that a leak of the
        // `BoundStatement` that binds the next values cannot leave
        // a pointer behind unseen.
        self.may_hold_static_binds = true;
    }

    fn raw_connection(&self) -> *mut ffi::sqlite3 {
        unsafe { ffi::sqlite3_db_handle(self.inner_statement.as_ptr()) }
    }

    pub(super) fn is_readonly(&self) -> bool {
        // SAFETY: `inner_statement` stays a live prepared statement until `Drop`.
        unsafe { ffi::sqlite3_stmt_readonly(self.inner_statement.as_ptr()) != 0 }
    }
}

#[derive(Clone, Copy)]
pub(super) enum QuerySensitivity {
    Public,
    Sensitive,
}

pub(super) fn ensure_sqlite_ok(
    code: libc::c_int,
    raw_connection: *mut ffi::sqlite3,
) -> QueryResult<()> {
    ensure_sqlite_ok_with_sensitivity(code, raw_connection, QuerySensitivity::Public)
}

pub(super) fn ensure_sqlite_ok_with_sensitivity(
    code: libc::c_int,
    raw_connection: *mut ffi::sqlite3,
    sensitivity: QuerySensitivity,
) -> QueryResult<()> {
    if code == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(match sensitivity {
            QuerySensitivity::Public => last_error(raw_connection),
            QuerySensitivity::Sensitive => redacted_last_error(raw_connection),
        })
    }
}

fn last_error(raw_connection: *mut ffi::sqlite3) -> Error {
    sqlite_error(
        last_error_code(raw_connection),
        last_error_message(raw_connection),
    )
}

/// Builds the error for the last failure without copying SQLite's message, which can quote the SQL.
fn redacted_last_error(raw_connection: *mut ffi::sqlite3) -> Error {
    let error_code = last_error_code(raw_connection);
    // SAFETY: `raw_connection` is live, and SQLite keeps this non-null NUL-terminated message valid until the next call on the connection, which happens only after the message is consumed below.
    let error_message = unsafe { CStr::from_ptr(ffi::sqlite3_errmsg(raw_connection)) };
    let error_kind = error_kind(error_code, error_message.to_bytes());
    let error_information = Box::new(SqliteErrorInformation {
        message: String::from("[REDACTED]"),
        native_code: error_code,
    });
    DatabaseError(error_kind, error_information)
}

/// Builds the error for an extended result code and the message SQLite gave with it.
pub(super) fn sqlite_error(error_code: libc::c_int, error_message: String) -> Error {
    let error_kind = error_kind(error_code, error_message.as_bytes());
    let error_information = Box::new(SqliteErrorInformation {
        message: error_message,
        native_code: error_code,
    });
    DatabaseError(error_kind, error_information)
}

fn error_kind(error_code: libc::c_int, error_message: &[u8]) -> DatabaseErrorKind {
    match error_code {
        ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY => {
            DatabaseErrorKind::UniqueViolation
        }
        ffi::SQLITE_CONSTRAINT_FOREIGNKEY => DatabaseErrorKind::ForeignKeyViolation,
        // SQLITE_CONSTRAINT_TRIGGER is returned for ON DELETE RESTRICT violations,
        // which are actually foreign key violations. We check the error message
        // to distinguish from user-defined trigger failures.
        ffi::SQLITE_CONSTRAINT_TRIGGER
            if error_message
                .windows(b"FOREIGN KEY constraint failed".len())
                .any(|bytes| bytes == b"FOREIGN KEY constraint failed") =>
        {
            DatabaseErrorKind::ForeignKeyViolation
        }
        ffi::SQLITE_CONSTRAINT_NOTNULL => DatabaseErrorKind::NotNullViolation,
        ffi::SQLITE_CONSTRAINT_CHECK => DatabaseErrorKind::CheckViolation,
        _ => DatabaseErrorKind::Unknown,
    }
}

pub(super) fn last_error_message(conn: *mut ffi::sqlite3) -> String {
    let c_str = unsafe { CStr::from_ptr(ffi::sqlite3_errmsg(conn)) };
    c_str.to_string_lossy().into_owned()
}

pub(super) fn last_error_code(conn: *mut ffi::sqlite3) -> libc::c_int {
    unsafe { ffi::sqlite3_extended_errcode(conn) }
}

impl Drop for Statement {
    fn drop(&mut self) {
        // An error only repeats the last failed step, which already returned it.
        unsafe { ffi::sqlite3_finalize(self.inner_statement.as_ptr()) };
    }
}

// A warning for future editors:
// Changing this code to something "simpler" may
// introduce undefined behaviour. Make sure you read
// the following discussions for details about
// the current version:
//
// * https://github.com/weiznich/diesel/pull/7
// * https://users.rust-lang.org/t/code-review-for-unsafe-code-in-diesel/66798/
// * https://github.com/rust-lang/unsafe-code-guidelines/issues/194
struct BoundStatement<'stmt, 'query> {
    statement: MaybeCached<'stmt, Statement>,
    // we need to store the query here to ensure no one does
    // drop it till the end of the statement
    // We use a boxed queryfragment here just to erase the
    // generic type, we use NonNull to communicate
    // that this is a shared buffer
    query: Option<NonNull<dyn QueryFragment<Sqlite> + 'query>>,
    // we need to store any owned bind values separately, as they are not
    // contained in the query itself. We use NonNull to
    // communicate that this is a shared buffer
    binds_to_free: Vec<(i32, Option<NonNull<[u8]>>)>,
    instrumentation: &'stmt mut dyn Instrumentation,
    has_error: bool,
    // `true` if `bind_buffers` bound each value without an error. In that
    // case `binds_to_free` holds each parameter that has a `SQLITE_STATIC`
    // pointer.
    binds_complete: bool,
}

impl<'stmt, 'query> BoundStatement<'stmt, 'query> {
    fn bind<T>(
        mut statement: MaybeCached<'stmt, Statement>,
        query: T,
        instrumentation: &'stmt mut dyn Instrumentation,
    ) -> QueryResult<BoundStatement<'stmt, 'query>>
    where
        T: QueryFragment<Sqlite> + QueryId + 'query,
    {
        // Don't use a trait object here to prevent using a virtual function call
        // For sqlite this can introduce a measurable overhead
        // Query is boxed here to make sure it won't move in memory anymore, so any bind
        // it could output would stay valid.
        let query = Box::new(query);
        // A leaked `BoundStatement` (for example a `LoadIter` given to
        // `mem::forget`) can leave the statement in a stepped state
        // and with pointers to freed memory bound.
        statement.prepare_for_new_binds();

        let mut ret = BoundStatement {
            statement,
            query: None,
            binds_to_free: Vec::new(),
            instrumentation,
            has_error: false,
            binds_complete: false,
        };

        let mut bind_collector = SqliteBindCollector::new();
        let bound = query
            .collect_binds(&mut bind_collector, &mut (), &Sqlite)
            .and_then(|()| ret.bind_buffers(bind_collector.binds));
        if let Err(e) = bound {
            ret.instrumentation.on_connection_event(
                crate::connection::InstrumentationEvent::FinishQuery {
                    query: &crate::debug_query(&*query),
                    error: Some(&e),
                },
            );
            return Err(e);
        }

        let query = query as Box<dyn QueryFragment<Sqlite> + 'query>;
        ret.query = NonNull::new(Box::into_raw(query));

        Ok(ret)
    }

    // This is a separated function so that
    // not the whole constructor is generic over the query type T.
    // This hopefully prevents binary bloat.
    fn bind_buffers(
        &mut self,
        binds: Vec<(SqliteBindValueRef<'_>, SqliteType)>,
    ) -> QueryResult<()> {
        let parameter_count = self
            .statement
            .parameter_count()
            .try_into()
            .unwrap_or(usize::MAX);
        if parameter_count != binds.len() {
            return Err(
                crate::connection::statement_cache::invalid_prepared_statement_parameter_count(
                    parameter_count,
                    binds.len(),
                ),
            );
        }

        // It is useful to preallocate `binds_to_free` because it
        // - Guarantees that pushing inside it cannot panic, which guarantees the `Drop`
        //   impl of `BoundStatement` will always re-`bind` as needed
        // - Avoids reallocations
        self.binds_to_free.reserve(
            binds
                .iter()
                .filter(|&(b, _)| {
                    matches!(
                        b,
                        SqliteBindValueRef::BorrowedBinary(_)
                            | SqliteBindValueRef::BorrowedString(_)
                            | SqliteBindValueRef::String(_)
                            | SqliteBindValueRef::Binary(_)
                    )
                })
                .count(),
        );
        for (bind_idx, (bind, tpe)) in (1..).zip(binds) {
            let is_borrowed_bind = matches!(
                bind,
                SqliteBindValueRef::BorrowedString(_) | SqliteBindValueRef::BorrowedBinary(_)
            );

            // It's safe to call bind here as:
            // * The type and value matches
            // * We ensure that corresponding buffers lives long enough below
            // * The statement is not used yet by `step` or anything else
            let res = unsafe { self.statement.bind(tpe, bind, bind_idx) }?;

            // it's important to push these only after
            // the call to bind succeeded, otherwise we might attempt to
            // call bind to an non-existing bind position in
            // the destructor
            if let Some(ptr) = res {
                // Store the id + pointer for a owned bind
                // as we must unbind and free them on drop
                self.binds_to_free.push((bind_idx, Some(ptr)));
            } else if is_borrowed_bind {
                // Store the id's of borrowed binds to unbind them on drop
                self.binds_to_free.push((bind_idx, None));
            }
        }
        self.binds_complete = true;
        Ok(())
    }

    fn finish_query_with_error(&mut self, e: &Error) {
        self.has_error = true;
        if let Some(q) = self.query {
            // it's safe to get a reference from this ptr as it's guaranteed to not be null
            let q = unsafe { q.as_ref() };
            self.instrumentation.on_connection_event(
                crate::connection::InstrumentationEvent::FinishQuery {
                    query: &crate::debug_query(&q),
                    error: Some(e),
                },
            );
        }
    }
}

impl Drop for BoundStatement<'_, '_> {
    fn drop(&mut self) {
        // First reset the statement, otherwise the bind calls
        // below will fails
        self.statement.reset();

        for (idx, buffer) in core::mem::take(&mut self.binds_to_free) {
            unsafe {
                // It's always safe to bind null values, as there is no buffer that needs to outlife something
                self.statement
                    .bind(SqliteType::Text, SqliteBindValueRef::Null, idx)
                    .expect(
                        "Binding a null value should never fail. \
                             If you ever see this error message please open \
                             an issue at diesels issue tracker containing \
                             code how to trigger this message.",
                    );
            }

            if let Some(buffer) = buffer {
                unsafe {
                    // Constructing the `Box` here is safe as we
                    // got the pointer from a box + it is guaranteed to be not null.
                    core::mem::drop(Box::from_raw(buffer.as_ptr()));
                }
            }
        }

        // Each parameter that had a `SQLITE_STATIC` pointer is `NULL` now.
        // If a bind failed, we do not know this for sure, so the next use
        // clears all bindings.
        if self.binds_complete {
            self.statement.may_hold_static_binds = false;
        }

        if let Some(query) = self.query {
            let query = unsafe {
                // Constructing the `Box` here is safe as we
                // got the pointer from a box + it is guaranteed to be not null.
                Box::from_raw(query.as_ptr())
            };
            if !self.has_error {
                self.instrumentation.on_connection_event(
                    crate::connection::InstrumentationEvent::FinishQuery {
                        query: &crate::debug_query(&query),
                        error: None,
                    },
                );
            }
            core::mem::drop(query);
            self.query = None;
        }
    }
}

#[allow(missing_debug_implementations)]
pub struct StatementUse<'stmt, 'query> {
    statement: BoundStatement<'stmt, 'query>,
    // SAFETY:
    // https://sqlite.org/c3ref/column_name.html
    // This pointer is valid as long as:
    // The returned string pointer is valid until either
    // the prepared statement is destroyed by sqlite3_finalize()
    // or until the statement is automatically reprepared by the first
    // call to sqlite3_step() for a particular run or until the next call
    // to sqlite3_column_name() or sqlite3_column_name16() on the same column.
    //
    // Step has an explicit `first` flag that resets this field
    // in this case
    // The `OnceCell` ensure that we never call
    // `sqlite3_column_name` again after populating this field
    //
    // We also assume that we are the owner of `statement` and the
    // inner pointer is not exposed anywhere else. This ensures
    // no one else can call the functions mentioned above
    //
    // We use `*const str` instead of `&str`
    // as this is essentially a self referential struct
    // as we borrow into `statement`
    column_names: OnceCell<Vec<*const str>>,
    transaction_manager: &'stmt mut AnsiTransactionManager,
}

impl<'stmt, 'query> StatementUse<'stmt, 'query> {
    pub(super) fn bind<T>(
        statement: MaybeCached<'stmt, Statement>,
        query: T,
        instrumentation: &'stmt mut dyn Instrumentation,
        transaction_manager: &'stmt mut AnsiTransactionManager,
    ) -> QueryResult<StatementUse<'stmt, 'query>>
    where
        T: QueryFragment<Sqlite> + QueryId + 'query,
    {
        Ok(Self {
            statement: BoundStatement::bind(statement, query, instrumentation)?,
            column_names: OnceCell::new(),
            transaction_manager,
        })
    }

    pub(super) fn run(mut self) -> QueryResult<()> {
        unsafe {
            // This is safe as we pass `first_step = true`
            // and we consume the statement so nobody could
            // access the columns later on anyway.
            self.step(true).map(|_| ())
        }
    }

    // This function is marked as unsafe incorrectly passing `false` to `first_step`
    // for a first call to this function could cause access to freed memory via
    // the cached column names.
    //
    // It's always safe to call this function with `first_step = true` as this removes
    // the cached column names
    pub(super) unsafe fn step(&mut self, first_step: bool) -> QueryResult<bool> {
        let step_result =
            unsafe { ffi::sqlite3_step(self.statement.statement.inner_statement.as_ptr()) };
        let res = match step_result {
            ffi::SQLITE_DONE => Ok(false),
            ffi::SQLITE_ROW => Ok(true),
            _ => {
                let raw_connection = self.statement.statement.raw_connection();
                let error = last_error(raw_connection);
                // SQLite ends the transaction on some failures, e.g. `ON CONFLICT ROLLBACK`.
                // SAFETY: the statement keeps its connection open, so `raw_connection` is valid.
                if unsafe { ffi::sqlite3_get_autocommit(raw_connection) } != 0 {
                    self.transaction_manager
                        .status
                        .set_rolled_back_by_database();
                }
                self.statement.finish_query_with_error(&error);
                Err(error)
            }
        };
        if first_step {
            self.column_names = OnceCell::new();
        }
        res
    }

    // The returned string pointer is valid until either the prepared statement is
    // destroyed by sqlite3_finalize() or until the statement is automatically
    // reprepared by the first call to sqlite3_step() for a particular run or
    // until the next call to sqlite3_column_name() or sqlite3_column_name16()
    // on the same column.
    //
    // https://sqlite.org/c3ref/column_name.html
    //
    // Note: This function is marked as unsafe, as calling it can invalidate
    // other existing column name pointers on the same column. To prevent that,
    // it should maximally be called once per column at all.
    unsafe fn column_name(&self, idx: i32) -> *const str {
        let name = {
            let column_name = unsafe {
                ffi::sqlite3_column_name(self.statement.statement.inner_statement.as_ptr(), idx)
            };
            assert!(
                !column_name.is_null(),
                "The Sqlite documentation states that it only returns a \
                 null pointer here if we are in a OOM condition."
            );
            unsafe { CStr::from_ptr(column_name) }
        };
        name.to_str().expect(
            "The Sqlite documentation states that this is UTF8. \
             If you see this error message something has gone \
             horribly wrong. Please open an issue at the \
             diesel repository.",
        ) as *const str
    }

    pub(super) fn column_count(&self) -> i32 {
        unsafe { ffi::sqlite3_column_count(self.statement.statement.inner_statement.as_ptr()) }
    }

    pub(super) fn index_for_column_name(&mut self, field_name: &str) -> Option<usize> {
        (0..self.column_count())
            .find(|idx| self.field_name(*idx) == Some(field_name))
            .map(|v| {
                v.try_into()
                    .expect("Diesel expects to run at least on a 32 bit platform")
            })
    }

    pub(super) fn field_name(&self, idx: i32) -> Option<&str> {
        let column_names = self.column_names.get_or_init(|| {
            let count = self.column_count();
            (0..count)
                .map(|idx| unsafe {
                    // By initializing the whole vec at once we ensure that
                    // we really call this only once.
                    self.column_name(idx)
                })
                .collect()
        });

        column_names
            .get(usize::try_from(idx).expect("Diesel expects to run at least on a 32 bit platform"))
            .and_then(|c| unsafe { c.as_ref() })
    }

    pub(super) fn copy_value(&self, idx: i32) -> QueryResult<Option<OwnedSqliteValue>> {
        match self.column_value(idx) {
            Some(ptr) => OwnedSqliteValue::copy_from_ptr(ptr),
            None => Ok(None),
        }
    }

    pub(super) fn column_value(&self, idx: i32) -> Option<NonNull<ffi::sqlite3_value>> {
        let ptr = unsafe {
            ffi::sqlite3_column_value(self.statement.statement.inner_statement.as_ptr(), idx)
        };
        NonNull::new(ptr)
    }

    pub(super) fn raw_connection(&self) -> *mut ffi::sqlite3 {
        self.statement.statement.raw_connection()
    }

    pub(super) fn is_readonly(&self) -> bool {
        self.statement.statement.is_readonly()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(miri))]
    use crate::prelude::*;
    #[cfg(not(miri))]
    use crate::sql_types::Text;

    // this is a regression test for
    // https://github.com/diesel-rs/diesel/issues/3558
    //
    // Reading sqlite's error message requires accessing memory allocated by
    // the native library, which is not supported when running under miri with
    // a native libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))] // ffi call
    #[diesel_test_helper::test]
    fn check_out_of_bounds_bind_does_not_panic_on_drop() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();

        let e = crate::sql_query("SELECT '?'")
            .bind::<Text, _>("foo")
            .execute(&mut conn);

        assert!(e.is_err());
        let e = e.unwrap_err();
        assert_eq!(
            e.to_string(),
            "prepared statement expected a different number of parameters than provided: Expected 0, provided: 1"
        );
    }

    // These tests read the bound values with `sqlite3_expanded_sql`.
    //
    // The first group checks that a leaked or dropped `BoundStatement` leaves no
    // `SQLITE_STATIC` pointer behind. The second group checks the invariant "if
    // `may_hold_static_binds` is false, no parameter holds such a pointer", and
    // also reads `sqlite3_stmt_busy`.
    #[cfg(not(miri))] // ffi call
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    mod static_binds {
        use super::super::{BoundStatement, RawConnection, Statement};
        use crate::connection::statement_cache::{MaybeCached, PrepareForCache};
        use crate::connection::{Instrumentation, InstrumentationEvent};
        use crate::sql_types::{Binary, Integer, Text};
        use alloc::boxed::Box;
        use alloc::string::String;
        use libsqlite3_sys as ffi;

        struct NoEvents;

        impl Instrumentation for NoEvents {
            fn on_connection_event(&mut self, _: InstrumentationEvent<'_>) {}
        }

        // The statement of the tests with four parameters
        const SQL: &str = "SELECT ?, ?, ?, ?";

        fn prepare(conn: &RawConnection, sql: &str) -> Statement {
            Statement::prepare(conn, sql, PrepareForCache::No, &[]).unwrap()
        }

        /// Returns the SQL of `stmt` with the bound values in place of the parameters.
        #[allow(unsafe_code)]
        fn expanded_sql(stmt: &Statement) -> String {
            // SAFETY: `inner_statement` is a live prepared statement. The
            // result is a C string that we must free with `sqlite3_free`.
            unsafe {
                let sql = ffi::sqlite3_expanded_sql(stmt.inner_statement.as_ptr());
                assert!(!sql.is_null());
                let ret = core::ffi::CStr::from_ptr(sql)
                    .to_string_lossy()
                    .into_owned();
                ffi::sqlite3_free(sql.cast());
                ret
            }
        }

        // `ToSql` creates the buffer while it serializes, so the connection owns it
        // (`SqliteBindValue::String`) and frees it in `BoundStatement::drop`. A `String`
        // given to `bind()` is borrowed from the query instead.
        #[derive(Debug)]
        struct OwnedText;

        impl crate::serialize::ToSql<Text, crate::sqlite::Sqlite> for OwnedText {
            fn to_sql<'b>(
                &'b self,
                out: &mut crate::serialize::Output<'b, '_, crate::sqlite::Sqlite>,
            ) -> crate::serialize::Result {
                out.set_value(String::from("owned"));
                Ok(crate::serialize::IsNull::No)
            }
        }

        #[allow(unsafe_code)]
        fn is_busy(stmt: &Statement) -> bool {
            // SAFETY: live statement
            unsafe { ffi::sqlite3_stmt_busy(stmt.inner_statement.as_ptr()) != 0 }
        }

        #[allow(unsafe_code)]
        fn step_once(stmt: &Statement) {
            // SAFETY: live statement
            let rc = unsafe { ffi::sqlite3_step(stmt.inner_statement.as_ptr()) };
            assert_eq!(rc, ffi::SQLITE_ROW);
        }

        // `ptr`s of leaked `BoundStatement`s. The type and lifetimes are erased so that
        // the borrow of the statement ends, which is what a leak does. `free_leaked`
        // gives the memory back, so that leak detection stays usable.
        fn leak(bound: BoundStatement<'_, '_>) -> *mut () {
            Box::into_raw(Box::new(bound)).cast()
        }

        #[allow(unsafe_code)]
        fn free_leaked(ptr: *mut ()) {
            // SAFETY: from `leak`, freed once. The statement outlives this call in each test.
            drop(unsafe { Box::from_raw(ptr.cast::<BoundStatement<'_, '_>>()) });
        }

        // A use that fails after it prepared the statement: its five values fit neither the
        // statement with one parameter nor the one with four. This shows the state that `bind`
        // leaves behind, as no new values are bound over it.
        fn failing_use(stmt: &mut Statement, events: &mut NoEvents) {
            let failed = BoundStatement::bind(
                MaybeCached::Cached(stmt),
                crate::sql_query("SELECT ?")
                    .bind::<Integer, _>(1)
                    .bind::<Integer, _>(2)
                    .bind::<Integer, _>(3)
                    .bind::<Integer, _>(4)
                    .bind::<Integer, _>(5),
                events,
            )
            .is_err();
            assert!(failed);
        }

        // binds a borrowed text, a borrowed blob, an owned text and an integer
        fn bind_all<'a>(
            stmt: &'a mut Statement,
            events: &'a mut NoEvents,
            text: &'a str,
            blob: &'a [u8],
        ) -> BoundStatement<'a, 'a> {
            BoundStatement::bind(
                MaybeCached::Cached(stmt),
                crate::sql_query(SQL)
                    .bind::<Text, _>(text)
                    .bind::<Binary, _>(blob)
                    .bind::<Text, _>(OwnedText)
                    .bind::<Integer, _>(7),
                events,
            )
            .unwrap()
        }

        // --- leaked and dropped statements with one parameter ---

        // A leaked `BoundStatement` does not run its `Drop` impl, so the
        // statement keeps a `SQLITE_STATIC` pointer to the borrowed value.
        // The next use must remove that pointer before it binds new values,
        // even if the new query does not bind a value to each parameter.
        #[diesel_test_helper::test]
        fn leaked_bound_statement_leaves_no_static_bind() {
            let conn = RawConnection::establish(":memory:").unwrap();
            let mut stmt = prepare(&conn, "SELECT ?");
            let mut events = NoEvents;
            // This value stays alive till the end of the test, so that
            // `sqlite3_expanded_sql` can read it before the fix.
            let value = String::from("borrowed");

            let bound = BoundStatement::bind(
                MaybeCached::Cached(&mut stmt),
                crate::sql_query("SELECT ?").bind::<Text, _>(value.as_str()),
                &mut events,
            )
            .unwrap();
            let leaked = leak(bound);
            assert_eq!(expanded_sql(&stmt), "SELECT 'borrowed'");

            // The next use removes the pointer before it binds a value, so we see
            // this even if the use fails.
            failing_use(&mut stmt, &mut events);
            assert_eq!(expanded_sql(&stmt), "SELECT NULL");

            drop(value);
            free_leaked(leaked);
        }

        // If the `BoundStatement` is dropped, it removes its pointers itself. Then the
        // next use must not clear the bindings, because `sqlite3_clear_bindings` makes
        // sqlite prepare some statements again.
        // If a bind fails, the use after that one clears all bindings.
        #[diesel_test_helper::test]
        fn bindings_are_cleared_only_after_a_failed_bind() {
            let conn = RawConnection::establish(":memory:").unwrap();
            let mut stmt = prepare(&conn, "SELECT ?");
            let mut events = NoEvents;

            let bound = BoundStatement::bind(
                MaybeCached::Cached(&mut stmt),
                crate::sql_query("SELECT ?").bind::<Integer, _>(7),
                &mut events,
            )
            .unwrap();
            drop(bound);

            // This use follows a use that ended normally, so it does not clear the
            // bindings. An integer has no pointer, so it is still bound.
            // The use fails, and does not know whether it bound all of its values, so ...
            failing_use(&mut stmt, &mut events);
            assert_eq!(expanded_sql(&stmt), "SELECT 7");

            // ... the next use clears all bindings.
            failing_use(&mut stmt, &mut events);
            assert_eq!(expanded_sql(&stmt), "SELECT NULL");
        }

        // --- the invariant, with four parameters ---

        // The statement has been stepped, then its `BoundStatement` was leaked. The next use
        // must remove each pointer, whether it came from a borrowed or from an owned value,
        // and must reset the statement, as binding to a running statement fails.
        #[diesel_test_helper::test]
        fn leaked_stepped_statement_is_reset_and_unbound() {
            let conn = RawConnection::establish(":memory:").unwrap();
            let mut stmt = prepare(&conn, SQL);
            let mut events = NoEvents;
            let (text, blob) = (String::from("borrowed"), alloc::vec![1_u8, 2, 3]);

            let bound = bind_all(&mut stmt, &mut events, &text, &blob);
            step_once(&bound.statement);
            let first_leak = leak(bound);
            assert!(is_busy(&stmt));
            assert_eq!(
                expanded_sql(&stmt),
                "SELECT 'borrowed', x'010203', 'owned', 7"
            );
            assert!(stmt.may_hold_static_binds);

            // A use that fails shows that each pointer is gone. This does not show the
            // reset, because the failed use resets the statement when it is dropped.
            failing_use(&mut stmt, &mut events);
            assert_eq!(expanded_sql(&stmt), "SELECT NULL, NULL, NULL, NULL");

            // A use that works shows the reset. Without the reset, sqlite rejects the bind
            // to the running statement, and `bind_all` panics on that error.
            let second_leak = {
                let bound = bind_all(&mut stmt, &mut events, &text, &blob);
                step_once(&bound.statement);
                leak(bound)
            };
            assert!(is_busy(&stmt));
            drop(bind_all(&mut stmt, &mut events, &text, &blob));
            assert_eq!(expanded_sql(&stmt), "SELECT NULL, NULL, NULL, 7");

            drop((text, blob));
            free_leaked(first_leak);
            free_leaked(second_leak);
        }

        // A normal use removes each pointer itself, keeps the flag in sync, and
        // leaves a value without a pointer alone, so that the next use does not clear.
        #[diesel_test_helper::test]
        fn dropped_bound_statement_removes_each_pointer_and_resets_flag() {
            let conn = RawConnection::establish(":memory:").unwrap();
            let mut stmt = prepare(&conn, SQL);
            let mut events = NoEvents;
            let (text, blob) = (String::from("borrowed"), alloc::vec![1_u8, 2, 3]);

            let bound = bind_all(&mut stmt, &mut events, &text, &blob);
            assert!(bound.statement.may_hold_static_binds);
            drop(bound);

            assert!(!stmt.may_hold_static_binds);
            assert!(!is_busy(&stmt));
            // text, blob and owned text are NULL, the integer has no pointer
            assert_eq!(expanded_sql(&stmt), "SELECT NULL, NULL, NULL, 7");
        }

        // A leak followed by a normal use brings the statement back to the fast path.
        #[diesel_test_helper::test]
        fn statement_recovers_after_a_leak() {
            let conn = RawConnection::establish(":memory:").unwrap();
            let mut stmt = prepare(&conn, SQL);
            let mut events = NoEvents;
            let (text, blob) = (String::from("borrowed"), alloc::vec![1_u8, 2, 3]);

            let leaked = leak(bind_all(&mut stmt, &mut events, &text, &blob));
            assert!(stmt.may_hold_static_binds);

            drop(bind_all(&mut stmt, &mut events, &text, &blob));
            assert!(!stmt.may_hold_static_binds, "the flag was not reset");
            assert_eq!(expanded_sql(&stmt), "SELECT NULL, NULL, NULL, 7");

            free_leaked(leaked);
        }
    }

    // Reading query results and sqlite's error messages requires accessing memory
    // allocated by the native library, which is not supported when running under
    // miri with a native libsqlite3 (`-Zmiri-native-lib`).
    #[cfg(not(miri))]
    mod finish_query {
        use crate::connection::{
            DefaultLoadingMode, Instrumentation, InstrumentationEvent, LoadConnection,
        };
        use crate::prelude::*;
        use crate::query_builder::{Query, QueryFragment, QueryId};
        use crate::row::Row;
        use crate::sql_types::{BigInt, Integer};
        use crate::sqlite::Sqlite;

        #[crate::declare_sql_function]
        extern "SQL" {
            fn abs(x: BigInt) -> BigInt;
        }

        #[derive(Debug, PartialEq)]
        enum QueryEvent {
            Start,
            Finish(Option<String>),
        }

        #[derive(Default)]
        struct RecordQueryEvents(Vec<QueryEvent>);

        impl Instrumentation for RecordQueryEvents {
            fn on_connection_event(&mut self, event: InstrumentationEvent<'_>) {
                match event {
                    InstrumentationEvent::StartQuery { .. } => self.0.push(QueryEvent::Start),
                    InstrumentationEvent::FinishQuery { error, .. } => self
                        .0
                        .push(QueryEvent::Finish(error.map(ToString::to_string))),
                    _ => {}
                }
            }
        }

        /// Runs `run` on a fresh connection and returns the query start and finish events it emitted.
        fn query_events(run: impl FnOnce(&mut SqliteConnection)) -> Vec<QueryEvent> {
            let mut connection = SqliteConnection::establish(":memory:").unwrap();
            connection.set_instrumentation(RecordQueryEvents::default());
            run(&mut connection);
            let recorder = connection
                .instrumentation()
                .as_any_mut()
                .downcast_mut::<RecordQueryEvents>()
                .unwrap();
            core::mem::take(&mut recorder.0)
        }

        /// Yields `1`, then fails with an integer overflow while stepping to the second row.
        fn overflow_on_second_row()
        -> impl Query<SqlType = BigInt> + QueryFragment<Sqlite> + QueryId + RunQueryDsl<SqliteConnection>
        {
            crate::select(1_i64.into_sql::<BigInt>())
                .union_all(crate::select(abs(i64::MIN.into_sql::<BigInt>())))
        }

        fn failed(message: &str) -> [QueryEvent; 2] {
            [QueryEvent::Start, QueryEvent::Finish(Some(message.into()))]
        }

        const SUCCEEDED: [QueryEvent; 2] = [QueryEvent::Start, QueryEvent::Finish(None)];

        #[diesel_test_helper::test]
        fn first_step_error() {
            let events = query_events(|connection| {
                let mut rows = crate::select(abs(i64::MIN.into_sql::<BigInt>()))
                    .load_iter::<i64, DefaultLoadingMode>(connection)
                    .unwrap();
                let error = rows.next().unwrap().unwrap_err();
                assert_eq!(error.to_string(), "integer overflow");
                assert!(rows.next().is_none());
            });
            assert_eq!(events, failed("integer overflow"));
        }

        #[diesel_test_helper::test]
        fn later_step_error() {
            let events = query_events(|connection| {
                let mut rows = overflow_on_second_row()
                    .load_iter::<i64, DefaultLoadingMode>(connection)
                    .unwrap();
                assert_eq!(rows.next().unwrap().unwrap(), 1);
                let error = rows.next().unwrap().unwrap_err();
                assert_eq!(error.to_string(), "integer overflow");
                assert!(rows.next().is_none());
            });
            assert_eq!(events, failed("integer overflow"));
        }

        #[diesel_test_helper::test]
        fn later_step_error_with_retained_row() {
            let events = query_events(|connection| {
                let mut rows = LoadConnection::<DefaultLoadingMode>::load(
                    connection,
                    overflow_on_second_row(),
                )
                .unwrap();
                let first = rows.next().unwrap().unwrap();
                let error = rows.next().unwrap().err().unwrap();
                assert_eq!(error.to_string(), "integer overflow");
                assert!(rows.next().is_none());
                assert_eq!(first.get_value::<BigInt, i64, _>(0).unwrap(), 1);
            });
            assert_eq!(events, failed("integer overflow"));
        }

        #[diesel_test_helper::test]
        fn execute_step_error() {
            let events = query_events(|connection| {
                let error = crate::select(abs(i64::MIN.into_sql::<BigInt>()))
                    .execute(connection)
                    .unwrap_err();
                assert_eq!(error.to_string(), "integer overflow");
            });
            assert_eq!(events, failed("integer overflow"));
        }

        #[diesel_test_helper::test]
        fn exhausted_rows() {
            let events = query_events(|connection| {
                let rows = crate::select(1_i64.into_sql::<BigInt>())
                    .load_iter::<i64, DefaultLoadingMode>(connection)
                    .unwrap()
                    .collect::<QueryResult<Vec<_>>>()
                    .unwrap();
                assert_eq!(rows, [1]);
            });
            assert_eq!(events, SUCCEEDED);
        }

        #[diesel_test_helper::test]
        fn rows_dropped_early() {
            let events = query_events(|connection| {
                let mut rows = overflow_on_second_row()
                    .load_iter::<i64, DefaultLoadingMode>(connection)
                    .unwrap();
                assert_eq!(rows.next().unwrap().unwrap(), 1);
            });
            assert_eq!(events, SUCCEEDED);
        }

        #[diesel_test_helper::test]
        fn bind_error() {
            let message = "prepared statement expected a different number of parameters than provided: Expected 1, provided: 2";
            let events = query_events(|connection| {
                // The typed query builder cannot produce a parameter count mismatch.
                let error = crate::sql_query("SELECT ?")
                    .bind::<Integer, _>(1)
                    .bind::<Integer, _>(2)
                    .execute(connection)
                    .unwrap_err();
                assert_eq!(error.to_string(), message);
            });
            assert_eq!(events, failed(message));
        }
    }
}
