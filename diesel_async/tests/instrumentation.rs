use crate::TestConnection;
use crate::users;
use assert_matches::assert_matches;
use diesel::QueryResult;
use diesel::connection::InstrumentationEvent;
use diesel::query_builder::AsQuery;
use diesel_async::AsyncConnection;
use diesel_async::AsyncConnectionCore;
use diesel_async::SimpleAsyncConnection;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::Mutex;

async fn connection_with_sean_and_tess_in_users_table() -> TestConnection {
    super::connection().await
}

#[derive(Debug, PartialEq)]
enum Event {
    StartQuery {
        query: String,
    },
    CacheQuery {
        sql: String,
    },
    FinishQuery {
        query: String,
        error: Option<String>,
    },
    BeginTransaction {
        depth: NonZeroU32,
    },
    CommitTransaction {
        depth: NonZeroU32,
    },
    RollbackTransaction {
        depth: NonZeroU32,
    },
}

impl From<InstrumentationEvent<'_>> for Event {
    fn from(value: InstrumentationEvent<'_>) -> Self {
        match value {
            InstrumentationEvent::StartEstablishConnection { .. } => unreachable!(),
            InstrumentationEvent::FinishEstablishConnection { .. } => unreachable!(),
            InstrumentationEvent::StartQuery { query, .. } => Event::StartQuery {
                query: query.to_string(),
            },
            InstrumentationEvent::CacheQuery { sql, .. } => Event::CacheQuery {
                sql: sql.to_owned(),
            },
            InstrumentationEvent::FinishQuery { query, error, .. } => Event::FinishQuery {
                query: query.to_string(),
                error: error.map(ToString::to_string),
            },
            InstrumentationEvent::BeginTransaction { depth, .. } => {
                Event::BeginTransaction { depth }
            }
            InstrumentationEvent::CommitTransaction { depth, .. } => {
                Event::CommitTransaction { depth }
            }
            InstrumentationEvent::RollbackTransaction { depth, .. } => {
                Event::RollbackTransaction { depth }
            }
            _ => unreachable!(),
        }
    }
}

async fn setup_test_case() -> (Arc<Mutex<Vec<Event>>>, TestConnection) {
    setup_test_case_with_connection(connection_with_sean_and_tess_in_users_table().await)
}

fn setup_test_case_with_connection(
    mut conn: TestConnection,
) -> (Arc<Mutex<Vec<Event>>>, TestConnection) {
    let events = Arc::new(Mutex::new(Vec::<Event>::new()));
    let events_to_check = events.clone();
    conn.set_instrumentation(move |event: InstrumentationEvent<'_>| {
        events.lock().unwrap().push(event.into());
    });
    assert_eq!(events_to_check.lock().unwrap().len(), 0);
    (events_to_check, conn)
}

#[tokio::test]
async fn check_events_are_emitted_for_batch_execute() {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.batch_execute("select 1").await.unwrap();

    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0],
        Event::StartQuery {
            query: String::from("select 1")
        }
    );
    assert_eq!(
        events[1],
        Event::FinishQuery {
            query: String::from("select 1"),
            error: None,
        }
    );
}

#[tokio::test]
async fn check_events_are_emitted_for_execute_returning_count() {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.execute_returning_count(users::table.as_query())
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_load() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_execute_returning_count_does_not_contain_cache_for_uncached_queries()
 {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.execute_returning_count(diesel::sql_query("select 1"))
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_load_does_not_contain_cache_for_uncached_queries() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = AsyncConnectionCore::load(&mut conn, diesel::sql_query("select 1"))
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_execute_returning_count_does_contain_error_for_failures() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = conn
        .execute_returning_count(diesel::sql_query("invalid"))
        .await;
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::FinishQuery { error: Some(_), .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_load_does_contain_error_for_failures() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = AsyncConnectionCore::load(&mut conn, diesel::sql_query("invalid")).await;
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::FinishQuery { error: Some(_), .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_execute_returning_count_repeat_does_not_repeat_cache() {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.execute_returning_count(users::table.as_query())
        .await
        .unwrap();
    conn.execute_returning_count(users::table.as_query())
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 5, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::StartQuery { .. });
    assert_matches!(events[4], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_load_repeat_does_not_repeat_cache() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    let _ = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 5, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::StartQuery { .. });
    assert_matches!(events[4], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_transaction() {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.transaction(async |_conn| QueryResult::Ok(()))
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 6, "{events:?}");
    assert_matches!(events[0], Event::BeginTransaction { .. });
    assert_matches!(events[1], Event::StartQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::CommitTransaction { .. });
    assert_matches!(events[4], Event::StartQuery { .. });
    assert_matches!(events[5], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_transaction_error() {
    let (events_to_check, mut conn) = setup_test_case().await;
    let _ = conn
        .transaction(async |_conn| {
            QueryResult::<()>::Err(diesel::result::Error::RollbackTransaction)
        })
        .await;
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 6, "{events:?}");
    assert_matches!(events[0], Event::BeginTransaction { .. });
    assert_matches!(events[1], Event::StartQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::RollbackTransaction { .. });
    assert_matches!(events[4], Event::StartQuery { .. });
    assert_matches!(events[5], Event::FinishQuery { .. });
}

#[tokio::test]
async fn check_events_transaction_nested() {
    let (events_to_check, mut conn) = setup_test_case().await;
    conn.transaction(async |conn| conn.transaction(async |_conn| QueryResult::Ok(())).await)
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 12, "{events:?}");
    assert_matches!(events[0], Event::BeginTransaction { .. });
    assert_matches!(events[1], Event::StartQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::BeginTransaction { .. });
    assert_matches!(events[4], Event::StartQuery { .. });
    assert_matches!(events[5], Event::FinishQuery { .. });
    assert_matches!(events[6], Event::CommitTransaction { .. });
    assert_matches!(events[7], Event::StartQuery { .. });
    assert_matches!(events[8], Event::FinishQuery { .. });
    assert_matches!(events[9], Event::CommitTransaction { .. });
    assert_matches!(events[10], Event::StartQuery { .. });
    assert_matches!(events[11], Event::FinishQuery { .. });
}

async fn setup_test_case_with_users() -> (Arc<Mutex<Vec<Event>>>, TestConnection) {
    use diesel::ExpressionMethods;
    use diesel_async::RunQueryDsl;

    let mut conn = super::connection().await;
    diesel::insert_into(users::table)
        .values((users::id.eq(1), users::name.eq("Sean")))
        .execute(&mut conn)
        .await
        .unwrap();
    diesel::insert_into(users::table)
        .values((users::id.eq(2), users::name.eq("Tess")))
        .execute(&mut conn)
        .await
        .unwrap();
    setup_test_case_with_connection(conn)
}

#[tokio::test]
async fn check_events_are_emitted_for_load_with_error_while_reading_rows() {
    #[cfg(not(feature = "sqlite"))]
    use futures_util::TryStreamExt;

    let (events_to_check, mut conn) = setup_test_case_with_users().await;
    // `id = 1` evaluates to `i64::MAX` and `id = 2` overflows signed 64-bit
    // `ABS(-9223372036854775808)` while producing rows. We intentionally collect
    // the full stream instead of assuming a specific row order or query plan.
    let query = diesel::sql_query("SELECT ABS(-9223372036854775806 - id) FROM users ORDER BY id");

    #[cfg(not(feature = "sqlite"))]
    let expected_error = {
        let mut stream = AsyncConnectionCore::load(&mut conn, query).await.unwrap();
        assert!(
            !events_to_check
                .lock()
                .unwrap()
                .iter()
                .any(|event| matches!(event, Event::FinishQuery { .. })),
            "FinishQuery must not be emitted before the rows are read"
        );
        let mut observed_error = None;
        while let Some(row) = futures_util::StreamExt::next(&mut stream).await {
            if let Err(err) = row {
                observed_error = Some(err.to_string());
                break;
            }
        }
        let err = observed_error.expect("expected overflow error while reading rows");
        // Polling again after the error and dropping must not emit a second FinishQuery.
        let _ = stream.try_next().await;
        drop(stream);
        err
    };

    #[cfg(feature = "sqlite")]
    let expected_error = {
        // SyncConnectionWrapper reads all rows eagerly inside spawn_blocking.
        AsyncConnectionCore::load(&mut conn, query)
            .await
            .err()
            .expect("expected overflow error while reading rows")
            .to_string()
    };

    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(
        &events[1],
        Event::FinishQuery { error: Some(err), .. } if err == &expected_error
    );
}

#[tokio::test]
async fn check_events_finish_query_for_load_is_emitted_after_rows_are_read() {
    use futures_util::TryStreamExt;

    let (events_to_check, mut conn) = setup_test_case_with_users().await;
    let stream = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    #[cfg(not(feature = "sqlite"))]
    assert!(
        !events_to_check
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::FinishQuery { .. })),
        "FinishQuery must not be emitted before the rows are read"
    );

    let rows = stream.try_collect::<Vec<_>>().await.unwrap();
    assert_eq!(rows.len(), 2);

    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { error: None, .. });
}

#[tokio::test]
async fn check_events_finish_query_for_load_is_emitted_when_stream_is_dropped_early() {
    use futures_util::TryStreamExt;

    let (events_to_check, mut conn) = setup_test_case_with_users().await;
    let mut stream = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    assert!(stream.try_next().await.unwrap().is_some());
    #[cfg(not(feature = "sqlite"))]
    assert!(
        !events_to_check
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::FinishQuery { .. })),
        "FinishQuery must not be emitted while unread rows remain"
    );
    drop(stream);

    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(events[1], Event::CacheQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { error: None, .. });
}

#[tokio::test]
async fn check_events_are_emitted_for_get_result_with_error_while_reading_rows() {
    use diesel::sql_types::BigInt;
    use diesel_async::RunQueryDsl;

    #[derive(diesel::QueryableByName, Debug)]
    struct Value {
        #[diesel(sql_type = BigInt, column_name = n)]
        _n: i64,
    }

    let (events_to_check, mut conn) = setup_test_case_with_users().await;
    let expected_error =
        diesel::sql_query("SELECT ABS(-9223372036854775806 - id) AS n FROM users ORDER BY id")
            .get_result::<Value>(&mut conn)
            .await
            .unwrap_err()
            .to_string();

    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::StartQuery { .. });
    assert_matches!(
        &events[1],
        Event::FinishQuery { error: Some(err), .. } if err == &expected_error
    );
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn check_instrumentation_is_accessible_after_stream_finishes() {
    use diesel::connection::Instrumentation;
    use futures_util::TryStreamExt;

    #[derive(Default)]
    struct Recorder(Vec<Event>);

    impl Instrumentation for Recorder {
        fn on_connection_event(&mut self, event: InstrumentationEvent<'_>) {
            self.0.push(event.into());
        }
    }

    let mut conn = super::connection().await;
    conn.set_instrumentation(Recorder::default());
    let mut stream = AsyncConnectionCore::load(&mut conn, users::table.as_query())
        .await
        .unwrap();
    while stream.try_next().await.unwrap().is_some() {}

    // The exhausted stream has released its shared instrumentation handle,
    // so `conn.instrumentation()` returns the underlying instrumentation and can be downcast.
    let recorder = conn
        .instrumentation()
        .as_any_mut()
        .downcast_mut::<Recorder>()
        .expect("underlying instrumentation should be downcastable after stream ends");
    assert_eq!(recorder.0.len(), 3, "{:?}", recorder.0);
    assert_matches!(recorder.0[0], Event::StartQuery { .. });
    assert_matches!(recorder.0[1], Event::CacheQuery { .. });
    assert_matches!(recorder.0[2], Event::FinishQuery { error: None, .. });
    drop(stream);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn check_transaction_commits_with_live_unread_stream() {
    use crate::connection_without_transaction;
    use diesel::{IntoSql, sql_types::Integer};
    use diesel_async::RunQueryDsl;
    use futures_util::TryStreamExt;

    let (events_to_check, mut conn) =
        setup_test_case_with_connection(connection_without_transaction().await);
    let mut stream = conn
        .transaction::<_, diesel::result::Error, _>(async |tx| {
            let mut stream = diesel::select(1_i32.into_sql::<Integer>())
                .load_stream::<i32>(tx)
                .await?;
            // Read the single row inside the transaction so `tokio-postgres`'s
            // bounded response channel cannot block `COMMIT` if the server splits
            // `DataRow` / `CommandComplete` / `ReadyForQuery` across TCP reads,
            // while leaving the stream unexhausted (still holding the shared
            // instrumentation handle) across `COMMIT` and the next transaction.
            assert_eq!(stream.try_next().await?, Some(1));
            Ok(stream)
        })
        .await
        .unwrap();

    // `conn.transaction` must also be able to start and commit another top-level
    // transaction while the previous `'static` stream is still open, and
    // `conn.instrumentation()` must not panic.
    let _ = conn.instrumentation();
    let val = conn
        .transaction::<i32, diesel::result::Error, _>(async |tx| {
            diesel::select(2_i32.into_sql::<Integer>())
                .get_result::<i32>(tx)
                .await
        })
        .await
        .unwrap();
    assert_eq!(val, 2);

    assert_eq!(stream.try_next().await.unwrap(), None);
    drop(stream);

    let events = events_to_check.lock().unwrap();
    let begin_count = events
        .iter()
        .filter(|e| matches!(e, Event::BeginTransaction { .. }))
        .count();
    let commit_count = events
        .iter()
        .filter(|e| matches!(e, Event::CommitTransaction { .. }))
        .count();
    let start_count = events
        .iter()
        .filter(|e| matches!(e, Event::StartQuery { .. }))
        .count();
    let finish_count = events
        .iter()
        .filter(|e| matches!(e, Event::FinishQuery { error: None, .. }))
        .count();
    assert_eq!(begin_count, 2, "{events:?}");
    assert_eq!(commit_count, 2, "{events:?}");
    assert_eq!(start_count, 6, "{events:?}");
    assert_eq!(finish_count, 6, "{events:?}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn check_replacing_instrumentation_keeps_live_stream_on_original_instrumentation() {
    use diesel::{IntoSql, sql_types::Integer};
    use diesel_async::RunQueryDsl;
    use futures_util::TryStreamExt;

    let (events_a, mut conn) = setup_test_case().await;
    let stream = diesel::select(1_i32.into_sql::<Integer>())
        .load_stream::<i32>(&mut conn)
        .await
        .unwrap();

    let (events_b, mut conn) = setup_test_case_with_connection(conn);
    let rows = stream.try_collect::<Vec<_>>().await.unwrap();
    assert_eq!(rows, vec![1]);

    {
        let events_a = events_a.lock().unwrap();
        assert_eq!(events_a.len(), 3, "{events_a:?}");
        assert_matches!(events_a[0], Event::StartQuery { .. });
        assert_matches!(events_a[1], Event::CacheQuery { .. });
        assert_matches!(events_a[2], Event::FinishQuery { error: None, .. });
    }

    assert!(events_b.lock().unwrap().is_empty());

    // Subsequent queries use the new instrumentation.
    let val = diesel::select(2_i32.into_sql::<Integer>())
        .get_result::<i32>(&mut conn)
        .await
        .unwrap();
    assert_eq!(val, 2);
    let events_b = events_b.lock().unwrap();
    assert_eq!(events_b.len(), 2, "{events_b:?}");
    assert_matches!(events_b[0], Event::StartQuery { .. });
    assert_matches!(events_b[1], Event::FinishQuery { error: None, .. });
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn check_events_transaction_builder() {
    use crate::connection_without_transaction;
    use diesel::result::Error;

    let (events_to_check, mut conn) =
        setup_test_case_with_connection(connection_without_transaction().await);
    conn.build_transaction()
        .run(async |_tx| Ok::<(), Error>(()))
        .await
        .unwrap();
    let events = events_to_check.lock().unwrap();
    assert_eq!(events.len(), 6, "{events:?}");
    assert_matches!(events[0], Event::BeginTransaction { .. });
    assert_matches!(events[1], Event::StartQuery { .. });
    assert_matches!(events[2], Event::FinishQuery { .. });
    assert_matches!(events[3], Event::CommitTransaction { .. });
    assert_matches!(events[4], Event::StartQuery { .. });
    assert_matches!(events[5], Event::FinishQuery { .. });
}
