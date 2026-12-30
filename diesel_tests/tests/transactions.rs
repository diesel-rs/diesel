use crate::schema::*;
use diesel::result::Error;
use diesel::*;

#[diesel_test_helper::test]
#[cfg(not(feature = "sqlite"))] // FIXME: This test is only valid when operating on a file and not :memory:
fn transaction_executes_fn_in_a_sql_transaction() {
    const TEST_NAME: &str = "transaction_executes_fn_in_a_sql_transaction";
    let conn_ddl = &mut connection_without_transaction();
    let _guard = setup_test_table(conn_ddl, TEST_NAME);
    let conn1 = &mut connection_without_transaction();
    let conn2 = &mut connection_without_transaction();

    fn get_count(conn: &mut TestConnection) -> i64 {
        count_test_table(conn, TEST_NAME)
    }

    conn1
        .transaction::<_, Error, _>(|conn1| {
            assert_eq!(0, get_count(conn1));
            assert_eq!(0, get_count(conn2));
            #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} DEFAULT VALUES")).execute(conn1)?;
            #[cfg(any(feature = "mysql", feature = "mariadb"))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} VALUES (DEFAULT)"))
                .execute(conn1)?;
            assert_eq!(1, get_count(conn1));
            assert_eq!(0, get_count(conn2));
            Ok(())
        })
        .unwrap();

    assert_eq!(1, get_count(conn1));
    assert_eq!(1, get_count(conn2));
}

#[diesel_test_helper::test]
fn transaction_returns_the_returned_value() {
    let conn1 = &mut connection_without_transaction();

    assert_eq!(Ok(1), conn1.transaction::<_, Error, _>(|_| Ok(1)));
}

#[diesel_test_helper::test]
fn transaction_is_rolled_back_when_returned_an_error() {
    let connection = &mut connection_without_transaction();
    let test_name = "transaction_is_rolled_back_when_returned_an_error";
    setup_temporary_test_table(connection, test_name);

    let _ = connection.transaction::<(), _, _>(|connection| {
        #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES"))
            .execute(connection)
            .unwrap();
        #[cfg(any(feature = "mysql", feature = "mariadb"))]
        diesel::sql_query(format!("INSERT INTO {test_name} VALUES (DEFAULT)"))
            .execute(connection)
            .unwrap();
        Err(Error::RollbackTransaction)
    });
    assert_eq!(0, count_test_table(connection, test_name));
}

// This test uses a SQLite3 fact to generate a rollback error,
// so that we can verify error. Reference:
// https://www.sqlite.org/lang_transaction.html
//
// The same trick cannot be used for PostgreSQL as it generates
// warning, but not error if a rollback is called twice. Reference:
// https://www.postgresql.org/docs/9.4/sql-rollback.html
//
// The same trick seems to work for MySQL as well based on the
// test result, but I cannot find a document support yet. Hence
// this test is marked for "sqlite" only as this moment. FIXME.
// This test reads query results, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[diesel_test_helper::test]
#[cfg(feature = "sqlite")]
fn transaction_rollback_returns_error() {
    let connection = &mut connection_without_transaction();
    let test_name = "transaction_rollback_returns_error";
    setup_temporary_test_table(connection, test_name);

    // Create a transaction that will fail to rollback.
    let r = connection.transaction::<usize, _, _>(|connection| {
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES"))
            .execute(connection)
            .unwrap();

        // This rollback would succeed, and cause any rollback later to fail.
        diesel::sql_query("ROLLBACK").execute(connection).unwrap();

        // Return any error to trigger a rollback that fails in this case.
        Err(Error::NotFound)
    });

    // Verify that the transaction failed with an error from database (and not the original
    // "NotFound").
    assert!(matches!(r.unwrap_err(), Error::DatabaseError(_, _)));

    assert_eq!(0, count_test_table(connection, test_name));
}

#[diesel_test_helper::test]
fn transactions_can_be_nested() {
    let connection = &mut connection_without_transaction();
    const TEST_NAME: &str = "transactions_can_be_nested";
    setup_temporary_test_table(connection, TEST_NAME);
    fn get_count(connection: &mut TestConnection) -> i64 {
        count_test_table(connection, TEST_NAME)
    }

    let _ = connection.transaction::<(), _, _>(|connection| {
        #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
        diesel::sql_query(format!("INSERT INTO {TEST_NAME} DEFAULT VALUES"))
            .execute(connection)
            .unwrap();
        #[cfg(any(feature = "mariadb", feature = "mysql"))]
        diesel::sql_query(format!("INSERT INTO {TEST_NAME} VALUES (DEFAULT)"))
            .execute(connection)
            .unwrap();
        assert_eq!(1, get_count(connection));
        let _ = connection.transaction::<(), _, _>(|connection| {
            #[cfg(not(any(feature = "mariadb", feature = "mysql")))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} DEFAULT VALUES"))
                .execute(connection)
                .unwrap();
            #[cfg(any(feature = "mariadb", feature = "mysql"))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} VALUES (DEFAULT)"))
                .execute(connection)
                .unwrap();
            assert_eq!(2, get_count(connection));
            Err(Error::RollbackTransaction)
        });
        assert_eq!(1, get_count(connection));
        let _ = connection.transaction::<(), Error, _>(|connection| {
            #[cfg(not(any(feature = "mariadb", feature = "mysql")))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} DEFAULT VALUES"))
                .execute(connection)
                .unwrap();
            #[cfg(any(feature = "mariadb", feature = "mysql"))]
            diesel::sql_query(format!("INSERT INTO {TEST_NAME} VALUES (DEFAULT)"))
                .execute(connection)
                .unwrap();
            assert_eq!(2, get_count(connection));
            Ok(())
        });
        assert_eq!(2, get_count(connection));
        Err(Error::RollbackTransaction)
    });
    assert_eq!(0, get_count(connection));
}

#[diesel_test_helper::test]
fn test_transaction_always_rolls_back() {
    let connection = &mut connection_without_transaction();
    let test_name = "test_transaction_always_rolls_back";
    setup_temporary_test_table(connection, test_name);

    let result = connection.test_transaction::<_, Error, _>(|connection| {
        #[cfg(not(any(feature = "mariadb", feature = "mysql")))]
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(connection)?;
        #[cfg(any(feature = "mariadb", feature = "mysql"))]
        diesel::sql_query(format!("INSERT INTO {test_name} VALUES (DEFAULT)"))
            .execute(connection)?;
        assert_eq!(1, count_test_table(connection, test_name));
        Ok("success")
    });
    assert_eq!(0, count_test_table(connection, test_name));
    assert_eq!("success", result);
}

#[diesel_test_helper::test]
#[should_panic(expected = "Transaction did not succeed")]
fn test_transaction_panics_on_error() {
    let connection = &mut connection_without_transaction();
    connection.test_transaction::<(), _, _>(|_| Err(()));
}

fn setup_temporary_test_table(connection: &mut TestConnection, table_name: &str) {
    use crate::schema_dsl::*;
    create_temporary_table(table_name, (integer("id").primary_key().auto_increment(),))
        .execute(connection)
        .unwrap();
}

#[must_use]
#[cfg(not(feature = "sqlite"))]
fn setup_test_table<'a>(connection: &'a mut TestConnection, table_name: &'a str) -> DropTable<'a> {
    use crate::schema_dsl::*;
    create_table(table_name, (integer("id").primary_key().auto_increment(),))
        .execute(connection)
        .unwrap();
    DropTable {
        connection,
        table_name,
        can_drop: true,
    }
}

fn count_test_table(connection: &mut TestConnection, table_name: &str) -> i64 {
    use diesel::dsl::sql;
    select(sql::<sql_types::BigInt>(&format!(
        "COUNT(*) FROM {table_name}"
    )))
    .first(connection)
    .unwrap()
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn commit_after_ignored_error_does_not_report_success() {
    let conn = &mut connection_without_transaction();
    let test_name = "commit_after_ignored_error_does_not_report_success";
    setup_temporary_test_table(conn, test_name);

    let result = conn.transaction::<_, Error, _>(|conn| {
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(conn)?;
        let _ = diesel::sql_query("SELECT 1/0").execute(conn);
        Ok(())
    });

    assert!(
        matches!(result, Err(Error::TransactionRolledBackByDatabase)),
        "COMMIT of an aborted PostgreSQL transaction must not report success, got {result:?}"
    );
    assert_eq!(0, count_test_table(conn, test_name));
    diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES"))
        .execute(conn)
        .expect("connection must stay usable after the aborted commit");
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn nested_transaction_recovers_after_statement_error() {
    let conn = &mut connection_without_transaction();
    let test_name = "nested_transaction_recovers_after_statement_error";
    setup_temporary_test_table(conn, test_name);

    let result = conn.transaction::<_, Error, _>(|conn| {
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(conn)?;
        let inner = conn.transaction::<_, Error, _>(|conn| {
            diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(conn)?;
            diesel::sql_query("SELECT 1/0").execute(conn)?;
            Ok(())
        });
        assert!(inner.is_err(), "inner transaction must fail, got {inner:?}");
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(conn)?;
        Ok(())
    });

    assert!(
        result.is_ok(),
        "ROLLBACK TO SAVEPOINT must recover the outer transaction, got {result:?}"
    );
    assert_eq!(2, count_test_table(conn, test_name));
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn recovered_transaction_commits() {
    let conn = &mut connection_without_transaction();
    let test_name = "recovered_transaction_commits";
    setup_temporary_test_table(conn, test_name);

    conn.transaction::<_, Error, _>(|conn| {
        diesel::sql_query(format!("INSERT INTO {test_name} DEFAULT VALUES")).execute(conn)?;
        diesel::sql_query("SAVEPOINT s").execute(conn)?;
        diesel::sql_query("SELECT 1/0").execute(conn).unwrap_err();
        diesel::sql_query("ROLLBACK TO s").execute(conn)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(1, count_test_table(conn, test_name));
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn deferred_constraint_failure_on_commit_is_reported() {
    let conn = &mut connection_without_transaction();
    diesel::sql_query("DROP TABLE IF EXISTS deferred_commit_child")
        .execute(conn)
        .unwrap();
    diesel::sql_query("DROP TABLE IF EXISTS deferred_commit_parent")
        .execute(conn)
        .unwrap();
    diesel::sql_query("CREATE TABLE deferred_commit_parent (id INTEGER PRIMARY KEY)")
        .execute(conn)
        .unwrap();
    diesel::sql_query(
        "CREATE TABLE deferred_commit_child (
            id INTEGER PRIMARY KEY REFERENCES deferred_commit_parent(id)
            DEFERRABLE INITIALLY DEFERRED
        )",
    )
    .execute(conn)
    .unwrap();

    let result = conn.transaction::<_, Error, _>(|conn| {
        diesel::sql_query("INSERT INTO deferred_commit_child VALUES (1)").execute(conn)?;
        Ok(())
    });
    assert!(
        matches!(result, Err(Error::DatabaseError(_, _))),
        "deferred foreign key failure on COMMIT must be reported, got {result:?}"
    );
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn regression_test_for_2123() {
    let conn = &mut connection_without_transaction();
    // fail once
    let _ret = conn.transaction(|conn| {
        let _ = conn.transaction(|conn| {
            // handling error
            match diesel::sql_query("SELECT foo").execute(conn) {
                // do nothing
                Ok(_) => unreachable!("This query should fail"),
                // ignore the error
                Err(e) => eprintln!("error occurred: {e}"),
            };
            Ok::<_, Error>(())
        });

        conn.transaction(|conn| {
            let ret = diesel::sql_query("SELECT 1").execute(conn);
            assert_eq!(Ok(1), ret);
            Ok::<_, Error>(())
        })
    });
    // other transaction
    let ret = conn
        .build_transaction()
        .serializable()
        .run(|conn| diesel::sql_query("SELECT 1").execute(conn));
    // must be Ok(1), but get Err(AlreadyInTransaction)
    assert_eq!(Ok(1), ret);
}
