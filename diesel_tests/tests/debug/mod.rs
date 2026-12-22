use crate::schema::TestBackend;
use diesel::*;

#[diesel_test_helper::test]
fn test_debug_count_output() {
    use crate::schema::users::dsl::*;
    let sql = debug_query::<TestBackend, _>(&users.count()).to_string();
    if cfg!(feature = "postgres") {
        assert_eq!(sql, r#"SELECT COUNT(*) FROM "users" -- binds: []"#);
    } else {
        assert_eq!(sql, "SELECT COUNT(*) FROM `users` -- binds: []");
    }
}

#[diesel_test_helper::test]
fn test_debug_output() {
    use crate::schema::users::dsl::*;
    let command = update(users.filter(id.eq(1))).set(name.eq("new_name"));
    let sql = debug_query::<TestBackend, _>(&command).to_string();
    if cfg!(feature = "postgres") {
        assert_eq!(
            sql,
            r#"UPDATE "users" SET "name" = $1 WHERE ("users"."id" = $2) -- binds: ["new_name", 1]"#
        )
    } else {
        assert_eq!(
            sql,
            r#"UPDATE `users` SET `name` = ? WHERE (`users`.`id` = ?) -- binds: ["new_name", 1]"#
        )
    }
}

#[diesel_test_helper::test]
fn test_debug_batch_insert() {
    use crate::schema::users::dsl::*;

    let values = vec![
        (name.eq("Sean"), hair_color.eq(Some("black"))),
        (name.eq("Tess"), hair_color.eq(None::<&str>)),
    ];
    let borrowed_command = insert_into(users).values(&values);
    let borrowed_sql_display = debug_query::<TestBackend, _>(&borrowed_command).to_string();
    let borrowed_sql_debug = format!("{:?}", debug_query::<TestBackend, _>(&borrowed_command));

    let owned_command = insert_into(users).values(values);
    let owned_sql_display = debug_query::<TestBackend, _>(&owned_command).to_string();
    let owned_sql_debug = format!("{:?}", debug_query::<TestBackend, _>(&owned_command));

    if cfg!(feature = "postgres") {
        assert_eq!(
            borrowed_sql_display,
            r#"INSERT INTO "users" ("name", "hair_color") VALUES ($1, $2), ($3, $4) -- binds: ["Sean", Some("black"), "Tess", None]"#
        );
        assert_eq!(
            borrowed_sql_debug,
            r#"Query { sql: "INSERT INTO \"users\" (\"name\", \"hair_color\") VALUES ($1, $2), ($3, $4)", binds: ["Sean", Some("black"), "Tess", None] }"#
        );

        assert_eq!(
            owned_sql_display,
            r#"INSERT INTO "users" ("name", "hair_color") VALUES ($1, $2), ($3, $4) -- binds: ["Sean", Some("black"), "Tess", None]"#
        );
        assert_eq!(
            owned_sql_debug,
            r#"Query { sql: "INSERT INTO \"users\" (\"name\", \"hair_color\") VALUES ($1, $2), ($3, $4)", binds: ["Sean", Some("black"), "Tess", None] }"#
        );
    } else {
        assert_eq!(
            borrowed_sql_display,
            r#"INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?), (?, ?) -- binds: ["Sean", Some("black"), "Tess", None]"#
        );
        assert_eq!(
            borrowed_sql_debug,
            r#"Query { sql: "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?), (?, ?)", binds: ["Sean", Some("black"), "Tess", None] }"#
        );

        assert_eq!(
            owned_sql_display,
            r#"INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?), (?, ?) -- binds: ["Sean", Some("black"), "Tess", None]"#
        );
        assert_eq!(
            owned_sql_debug,
            r#"Query { sql: "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?), (?, ?)", binds: ["Sean", Some("black"), "Tess", None] }"#
        );
    }
}

#[diesel_test_helper::test]
#[cfg(feature = "sqlite")]
fn test_insert_with_default() {
    // This test ensures that we've implemented `debug_query` for batch insert
    // containing a default value on sqlite
    // This requires a separate impl because it's more than one sql statement that
    // is executed

    use crate::schema::users::dsl::*;

    let values = vec![
        (Some(name.eq("Sean")), hair_color.eq(Some("black"))),
        (Some(name.eq("Tess")), hair_color.eq(None::<&str>)),
    ];
    let borrowed_command = insert_into(users).values(&values);
    let borrowed_sql_display = debug_query::<TestBackend, _>(&borrowed_command).to_string();
    let borrowed_sql_debug = format!("{:?}", debug_query::<TestBackend, _>(&borrowed_command));

    let owned_command = insert_into(users).values(values);
    let owned_sql_display = debug_query::<TestBackend, _>(&owned_command).to_string();
    let owned_sql_debug = format!("{:?}", debug_query::<TestBackend, _>(&owned_command));

    assert_eq!(
        borrowed_sql_display,
        r#"BEGIN;
INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: ["Sean", Some("black")]
INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: ["Tess", None]
COMMIT;
"#
    );
    assert_eq!(
        borrowed_sql_debug,
        r#"Query { sql: ["BEGIN", "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: [\"Sean\", Some(\"black\")]", "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: [\"Tess\", None]", "COMMIT"], binds: [] }"#
    );

    assert_eq!(
        owned_sql_display,
        r#"BEGIN;
INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: ["Sean", Some("black")]
INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: ["Tess", None]
COMMIT;
"#
    );
    assert_eq!(
        owned_sql_debug,
        r#"Query { sql: ["BEGIN", "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: [\"Sean\", Some(\"black\")]", "INSERT INTO `users` (`name`, `hair_color`) VALUES (?, ?) -- binds: [\"Tess\", None]", "COMMIT"], binds: [] }"#
    );
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn test_upsert() {
    // this test ensures we get the right debug string for upserts
    use crate::schema::users::dsl::*;

    let values = vec![
        (name.eq("Sean"), hair_color.eq(Some("black"))),
        (name.eq("Tess"), hair_color.eq(None::<&str>)),
    ];

    let upsert_command_single_where = insert_into(users)
        .values(&values)
        .on_conflict(hair_color)
        .filter_target(hair_color.eq("black"))
        .do_nothing();
    let upsert_single_where_sql_display =
        debug_query::<TestBackend, _>(&upsert_command_single_where).to_string();

    assert_eq!(
        upsert_single_where_sql_display,
        r#"INSERT INTO "users" ("name", "hair_color") VALUES ($1, $2), ($3, $4) ON CONFLICT ("hair_color") WHERE ("users"."hair_color" = $5) DO NOTHING -- binds: ["Sean", Some("black"), "Tess", None, "black"]"#
    );

    let upsert_command_second_where = insert_into(users)
        .values(&values)
        .on_conflict(hair_color)
        .filter_target(hair_color.eq("black"))
        .filter_target(name.eq("Sean"))
        .do_nothing();

    let upsert_second_where_sql_display =
        debug_query::<TestBackend, _>(&upsert_command_second_where).to_string();

    assert_eq!(
        upsert_second_where_sql_display,
        r#"INSERT INTO "users" ("name", "hair_color") VALUES ($1, $2), ($3, $4) ON CONFLICT ("hair_color") WHERE (("users"."hair_color" = $5) AND ("users"."name" = $6)) DO NOTHING -- binds: ["Sean", Some("black"), "Tess", None, "black", "Sean"]"#
    );
}

#[diesel_test_helper::test]
#[cfg(feature = "postgres")]
fn test_on_conflict_do_select_sql() {
    use crate::schema::users::dsl::*;
    use diesel::internal::table_macro::returning::{
        InsertStmtKind, InsertStmtWithOnConflictDoSelect,
    };
    use diesel::query_builder::InsertStatement;
    use diesel::query_dsl::methods::FilterDsl;
    use diesel::upsert::excluded;

    fn assert_do_select_kind<T, V, Op, Ret>(_: &InsertStatement<T, V, Op, Ret>)
    where
        T: diesel::QuerySource,
        V: InsertStmtKind<StmtKind = InsertStmtWithOnConflictDoSelect>,
    {
    }

    let query = || {
        insert_into(users)
            .values((id.eq(1), name.eq("new")))
            .on_conflict(id)
            .filter_target(id.gt(0))
            .do_select()
            .filter(name.ne(excluded(name)))
            .returning(name)
    };

    assert_do_select_kind(&query());
    assert_eq!(
        debug_query::<TestBackend, _>(&query()).to_string(),
        r#"INSERT INTO "users" ("id", "name") VALUES ($1, $2) ON CONFLICT ("id") WHERE ("users"."id" > $3) DO SELECT WHERE ("users"."name" != excluded."name") RETURNING "users"."name" -- binds: [1, "new", 0]"#
    );

    for (query, expected) in [
        (query().for_update(), " DO SELECT FOR UPDATE WHERE "),
        (
            query().for_no_key_update(),
            " DO SELECT FOR NO KEY UPDATE WHERE ",
        ),
        (query().for_share(), " DO SELECT FOR SHARE WHERE "),
        (query().for_key_share(), " DO SELECT FOR KEY SHARE WHERE "),
    ] {
        assert!(
            debug_query::<TestBackend, _>(&query)
                .to_string()
                .contains(expected)
        );
    }

    let query = insert_into(users)
        .values((id.eq(1), name.eq("new")))
        .returning(id)
        .on_conflict(diesel::upsert::on_constraint("users_pkey"))
        .do_select();
    assert_eq!(
        debug_query::<TestBackend, _>(&query).to_string(),
        r#"INSERT INTO "users" ("id", "name") VALUES ($1, $2) ON CONFLICT ON CONSTRAINT "users_pkey" DO SELECT RETURNING "users"."id" -- binds: [1, "new"]"#
    );
}
