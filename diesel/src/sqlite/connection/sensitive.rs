use super::SqliteConnection;
use crate::connection::{
    AnsiTransactionManager, Connection, InstrumentationEvent, SimpleConnection, TransactionManager,
};
use crate::prelude::*;
use crate::result::{DatabaseErrorKind, Error};
use crate::sqlite::{
    AuthorizerContext, AuthorizerDecision, CommitDecision, SqliteTraceEvent, SqliteTraceFlags,
};
use std::sync::{Arc, Mutex};

const KEY: &str = "synthetic_key_7c91a2";
const REDACTED: &str = "[REDACTED]";

/// A query event as its instrumentation displays it.
#[derive(Debug, PartialEq)]
enum Observed {
    Start {
        query: String,
    },
    Finish {
        query: String,
        error: Option<String>,
    },
}

impl Observed {
    fn start() -> Self {
        Self::Start {
            query: REDACTED.into(),
        }
    }

    fn success() -> Self {
        Self::Finish {
            query: REDACTED.into(),
            error: None,
        }
    }

    fn failure() -> Self {
        Self::Finish {
            query: REDACTED.into(),
            error: Some(REDACTED.into()),
        }
    }
}

fn connection() -> SqliteConnection {
    SqliteConnection::establish(":memory:").unwrap()
}

fn observe(connection: &mut SqliteConnection) -> Arc<Mutex<Vec<Observed>>> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&events);
    connection.set_instrumentation(move |event: InstrumentationEvent<'_>| {
        assert!(!format!("{event:?}").contains(KEY));
        let observed = match event {
            InstrumentationEvent::StartQuery { query, .. } => Observed::Start {
                query: query.to_string(),
            },
            InstrumentationEvent::FinishQuery { query, error, .. } => Observed::Finish {
                query: query.to_string(),
                error: error.map(ToString::to_string),
            },
            _ => return,
        };
        records.lock().unwrap().push(observed);
    });
    events
}

#[diesel_test_helper::test]
fn sensitive_execution_redacts_success_and_failure_diagnostics() {
    let mut connection = connection();
    let events = observe(&mut connection);
    connection
        .batch_execute_sensitive(c"PRAGMA key = 'synthetic_key_7c91a2'")
        .unwrap();
    let error = connection
        .batch_execute_sensitive(c"SELECT synthetic_key_7c91a2")
        .unwrap_err();
    assert!(matches!(
        error,
        Error::DatabaseError(DatabaseErrorKind::Unknown, _)
    ));
    assert!(!format!("{error:?}\n{error}").contains(KEY));
    assert_eq!(
        *events.lock().unwrap(),
        [
            Observed::start(),
            Observed::success(),
            Observed::start(),
            Observed::failure()
        ]
    );
}

#[cfg(all(
    feature = "std",
    not(all(target_family = "wasm", target_os = "unknown"))
))]
#[test]
fn sensitive_callback_error_does_not_reach_panic_hook() {
    let stderr = super::oom_test_support::run_in_child(|| {
        let error = connection()
            .batch_execute_sensitive(c"SELECT diesel_manage_updated_at('synthetic_key_7c91a2')")
            .unwrap_err();
        assert!(matches!(error, Error::DatabaseError(..)));
        assert!(!format!("{error:?}\n{error}").contains(KEY));
    });
    assert!(stderr.is_empty(), "{stderr:?}");
}

#[diesel_test_helper::test]
fn sensitive_execution_preserves_authorization() {
    let mut connection = connection();
    let decisions = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&decisions);
    connection.on_authorize(move |context| match context {
        AuthorizerContext::Pragma(pragma) if pragma.name == Some("key") => {
            assert_eq!(pragma.argument, Some(KEY));
            observed.lock().unwrap().push(AuthorizerDecision::Deny);
            AuthorizerDecision::Deny
        }
        _ => AuthorizerDecision::Allow,
    });
    let events = observe(&mut connection);
    for _ in 0..2 {
        let error = connection
            .batch_execute_sensitive(c"PRAGMA key = 'synthetic_key_7c91a2'")
            .unwrap_err();
        assert!(matches!(
            error,
            Error::DatabaseError(DatabaseErrorKind::Unknown, _)
        ));
    }
    assert_eq!(decisions.lock().unwrap().len(), 2);
    assert_eq!(
        *events.lock().unwrap(),
        [
            Observed::start(),
            Observed::failure(),
            Observed::start(),
            Observed::failure()
        ]
    );
}

#[diesel_test_helper::test]
fn sensitive_execution_preserves_constraint_error_categories() {
    let mut connection = connection();
    connection
        .batch_execute(&format!(
            "CREATE TABLE {KEY} (id INTEGER PRIMARY KEY, v INTEGER NOT NULL CHECK (v > 0))"
        ))
        .unwrap();
    let events = observe(&mut connection);
    connection
        .batch_execute_sensitive(c"INSERT INTO synthetic_key_7c91a2 VALUES (1, 1)")
        .unwrap();
    for (sql, expected) in [
        (
            c"INSERT INTO synthetic_key_7c91a2 VALUES (1, 2)",
            DatabaseErrorKind::UniqueViolation,
        ),
        (
            c"INSERT INTO synthetic_key_7c91a2 VALUES (2, NULL)",
            DatabaseErrorKind::NotNullViolation,
        ),
        (
            c"INSERT INTO synthetic_key_7c91a2 VALUES (2, -1)",
            DatabaseErrorKind::CheckViolation,
        ),
    ] {
        let Error::DatabaseError(kind, info) = connection.batch_execute_sensitive(sql).unwrap_err()
        else {
            panic!("expected a database error");
        };
        assert_eq!(kind, expected);
        assert!(!info.message().contains(KEY));
    }
    assert_eq!(
        *events.lock().unwrap(),
        [
            Observed::start(),
            Observed::success(),
            Observed::start(),
            Observed::failure(),
            Observed::start(),
            Observed::failure(),
            Observed::start(),
            Observed::failure()
        ]
    );
}

#[diesel_test_helper::test]
fn sensitive_execution_preserves_foreign_key_error_categories() {
    let mut connection = connection();
    connection
        .batch_execute(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (parent_id INTEGER REFERENCES parent(id) ON DELETE RESTRICT);
             INSERT INTO parent VALUES (1);
             INSERT INTO child VALUES (1)",
        )
        .unwrap();
    let events = observe(&mut connection);
    for query in [c"DELETE FROM parent", c"INSERT INTO child VALUES (2)"] {
        let error = connection.batch_execute_sensitive(query).unwrap_err();
        assert!(matches!(
            error,
            Error::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, _)
        ));
    }
    assert_eq!(
        *events.lock().unwrap(),
        [
            Observed::start(),
            Observed::failure(),
            Observed::start(),
            Observed::failure()
        ]
    );
}

#[diesel_test_helper::test]
fn sensitive_execution_keeps_raw_tracing_privileged_and_finishes_statements() {
    let mut connection = connection();
    let trace = Arc::new(Mutex::new(Vec::new()));
    let records = Arc::clone(&trace);
    connection.on_trace(
        SqliteTraceFlags::STMT | SqliteTraceFlags::PROFILE,
        move |event| {
            if let SqliteTraceEvent::Statement { sql, .. } | SqliteTraceEvent::Profile { sql, .. } =
                event
            {
                records.lock().unwrap().push(sql.to_owned());
            }
        },
    );
    let events = observe(&mut connection);
    connection.batch_execute_sensitive(c"PRAGMA key = 'synthetic_key_7c91a2'; CREATE TABLE complete (id INTEGER); INSERT INTO complete VALUES (1) RETURNING id; INSERT INTO complete VALUES (2)").unwrap();
    assert!(trace.lock().unwrap().iter().any(|sql| sql.contains(KEY)));
    assert_eq!(
        *events.lock().unwrap(),
        [Observed::start(), Observed::success()]
    );
    assert_no_statements(&mut connection);
    crate::table! { complete (id) { id -> Integer, } }
    assert_eq!(
        complete::table
            .select(complete::id)
            .load::<i32>(&mut connection)
            .unwrap(),
        [1, 2]
    );
}

#[expect(
    unsafe_code,
    reason = "SQLite statement enumeration only reads the borrowed connection"
)]
fn assert_no_statements(connection: &mut SqliteConnection) {
    // SAFETY: The callback only enumerates statements on the live borrowed connection.
    unsafe {
        connection.with_raw_connection(|raw| {
            assert!(super::ffi::sqlite3_next_stmt(raw, core::ptr::null_mut()).is_null());
        });
    }
}

#[diesel_test_helper::test]
fn sensitive_execution_reconciles_an_aborted_transaction() {
    let mut connection = connection();
    connection
        .batch_execute("CREATE TABLE rolled_back (id INTEGER)")
        .unwrap();
    connection.on_commit(|| CommitDecision::Rollback);
    connection.begin_test_transaction().unwrap();
    let events = observe(&mut connection);
    let error = connection
        .batch_execute_sensitive(
            c"INSERT INTO rolled_back VALUES (1); COMMIT; PRAGMA key = 'synthetic_key_7c91a2'",
        )
        .unwrap_err();
    assert!(matches!(error, Error::DatabaseError(_, _)));
    connection.remove_commit_hook();
    assert!(matches!(
        connection.batch_execute_sensitive(c"SELECT 1"),
        Err(Error::TransactionRolledBackByDatabase)
    ));
    assert_eq!(
        *events.lock().unwrap(),
        [Observed::start(), Observed::failure()]
    );
    AnsiTransactionManager::rollback_transaction(&mut connection).unwrap();
    connection.transaction::<_, Error, _>(|_| Ok(())).unwrap();
    crate::table! { rolled_back (id) { id -> Integer, } }
    assert_eq!(
        rolled_back::table
            .count()
            .get_result::<i64>(&mut connection)
            .unwrap(),
        0
    );
}
