use crate::schema::TestBackend;
#[cfg(not(any(feature = "mysql", feature = "mariadb")))]
use crate::schema::connection;
#[cfg(any(feature = "mysql", feature = "mariadb"))]
use crate::schema::connection_without_transaction as connection;
#[cfg(feature = "postgres")]
use diesel::connection::SimpleConnection;
use diesel::debug_query;
use diesel::prelude::*;

table! {
    drop_table_debug_target (id) {
        id -> Integer,
    }
}

#[diesel_test_helper::test]
fn drop_table_debug_sql() {
    let query = drop_table_debug_target::table.drop_table();
    let sql = debug_query::<TestBackend, _>(&query).to_string();

    if cfg!(feature = "postgres") {
        assert_eq!(r#"DROP TABLE "drop_table_debug_target" -- binds: []"#, sql);
    } else {
        assert_eq!("DROP TABLE `drop_table_debug_target` -- binds: []", sql);
    }
}

// One value per table, so `Eq` can only be checked at the type level.
#[diesel_test_helper::test]
fn drop_table_statement_implements_eq() {
    fn assert_eq_impl<T: Eq>(_: &T) {}

    assert_eq_impl(&drop_table_debug_target::table.drop_table());
    assert_eq_impl(&drop_table_debug_target::table.drop_table().if_exists());
}

#[diesel_test_helper::test]
fn drop_table_if_exists_debug_sql() {
    let query = drop_table_debug_target::table.drop_table().if_exists();
    let sql = debug_query::<TestBackend, _>(&query).to_string();

    if cfg!(feature = "postgres") {
        assert_eq!(
            r#"DROP TABLE IF EXISTS "drop_table_debug_target" -- binds: []"#,
            sql
        );
    } else {
        assert_eq!(
            "DROP TABLE IF EXISTS `drop_table_debug_target` -- binds: []",
            sql
        );
    }
}

#[diesel_test_helper::test]
fn drop_table_uses_sql_name() {
    table! {
        #[sql_name = "drop_table_debug_target"]
        drop_table_debug_target_alias (id) {
            id -> Integer,
        }
    }

    let query = drop_table_debug_target_alias::table.drop_table();
    let sql = debug_query::<TestBackend, _>(&query).to_string();

    if cfg!(feature = "postgres") {
        assert_eq!(r#"DROP TABLE "drop_table_debug_target" -- binds: []"#, sql);
    } else {
        assert_eq!("DROP TABLE `drop_table_debug_target` -- binds: []", sql);
    }
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn drop_table_schema_qualified_debug_sql() {
    table! {
        custom_schema.drop_table_custom_schema (id) {
            id -> Int4,
        }
    }

    let query = drop_table_custom_schema::table.drop_table().if_exists();
    let sql = debug_query::<TestBackend, _>(&query).to_string();

    assert_eq!(
        r#"DROP TABLE IF EXISTS "custom_schema"."drop_table_custom_schema" -- binds: []"#,
        sql
    );
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn drop_table_cascade_debug_sql() {
    let query = drop_table_debug_target::table
        .drop_table()
        .if_exists()
        .cascade();
    let sql = debug_query::<TestBackend, _>(&query).to_string();

    assert_eq!(
        r#"DROP TABLE IF EXISTS "drop_table_debug_target" CASCADE -- binds: []"#,
        sql
    );
}

// This test reads an error message, which requires reading memory
// allocated by the native sqlite library. Miri cannot track the
// provenance of that memory when using `-Zmiri-native-lib`.
#[cfg(not(miri))]
#[diesel_test_helper::test]
fn drop_table_drops_existing_table() {
    use crate::schema_dsl::*;

    table! {
        drop_table_runtime_target (id) {
            id -> Integer,
        }
    }

    let connection = &mut connection();
    create_temporary_table("drop_table_runtime_target", (integer("id").primary_key(),))
        .execute(connection)
        .unwrap();

    drop_table_runtime_target::table
        .drop_table()
        .execute(connection)
        .unwrap();

    let result = diesel::insert_into(drop_table_runtime_target::table)
        .values(drop_table_runtime_target::id.eq(1))
        .execute(connection);
    assert!(result.is_err());
}

#[diesel_test_helper::test]
fn drop_table_if_exists_accepts_absent_table() {
    table! {
        drop_table_if_exists_target (id) {
            id -> Integer,
        }
    }

    drop_table_if_exists_target::table
        .drop_table()
        .if_exists()
        .execute(&mut connection())
        .unwrap();
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn drop_table_cascade_removes_dependent_constraints() {
    table! {
        drop_table_cascade_parent (id) {
            id -> Integer,
        }
    }
    table! {
        drop_table_cascade_child (id) {
            id -> Integer,
            parent_id -> Integer,
        }
    }

    let connection = &mut connection();
    // The test schema DSL cannot declare foreign keys.
    connection
        .batch_execute(
            "CREATE TEMPORARY TABLE drop_table_cascade_parent (id INTEGER PRIMARY KEY);\
         CREATE TEMPORARY TABLE drop_table_cascade_child (\
             id INTEGER PRIMARY KEY,\
             parent_id INTEGER NOT NULL REFERENCES drop_table_cascade_parent(id)\
         )",
        )
        .unwrap();
    let blocked = connection.transaction(|connection| {
        drop_table_cascade_parent::table
            .drop_table()
            .execute(connection)
    });
    assert!(matches!(
        blocked,
        Err(diesel::result::Error::DatabaseError(_, information))
            if information.sqlstate() == Some(diesel::pg::sql_state::DEPENDENT_OBJECTS_STILL_EXIST)
    ));

    drop_table_cascade_parent::table
        .drop_table()
        .cascade()
        .execute(connection)
        .unwrap();

    // `CASCADE` removes the foreign key and leaves the child table intact.
    let result = diesel::insert_into(drop_table_cascade_child::table)
        .values((
            drop_table_cascade_child::id.eq(1),
            drop_table_cascade_child::parent_id.eq(1),
        ))
        .execute(connection);
    assert_eq!(Ok(1), result);
}
