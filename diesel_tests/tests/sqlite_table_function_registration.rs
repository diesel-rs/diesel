use diesel::connection::{LoadConnection, SimpleConnection};
use diesel::prelude::*;
use diesel::result::Error;
use diesel::row::Row;
use diesel::sql_types::{Integer, Text};
use diesel::sqlite::{SqliteBindValue, SqliteFunctionBehavior, SqliteTableFunction};

diesel::table! {
    grants (id) {
        id -> Integer,
        role -> Text,
        name -> Text,
    }
}

diesel::table! {
    grantees (name) {
        name -> Text,
        role -> Text,
    }
}

diesel::table! {
    typed (number) {
        number -> Integer,
        label -> Nullable<Text>,
        payload -> Binary,
        ratio -> Double,
    }
}

diesel::table! {
    countdown (value) {
        value -> Integer,
        start -> Integer,
    }
}

diesel::table! {
    single (value) {
        value -> Text,
    }
}

diesel::allow_tables_to_appear_in_same_query!(grants, grantees);

fn connection() -> SqliteConnection {
    let mut connection = SqliteConnection::establish(":memory:").unwrap();
    connection
        .batch_execute(
            "CREATE TABLE grants (id INTEGER PRIMARY KEY, role TEXT NOT NULL, name TEXT NOT NULL);
             INSERT INTO grants (role, name) VALUES ('admin', 'alice'), ('admin', 'bob'), ('guest', 'carol');",
        )
        .unwrap();
    connection
}

fn register_grantees(connection: &mut SqliteConnection, behavior: SqliteFunctionBehavior) {
    let function = SqliteTableFunction::builder("grantees")
        .column("name")
        .parameter("role")
        .behavior(behavior)
        .implementation(|connection, arguments, rows| {
            let role = arguments
                .get_value::<Text, String, _>(0)
                .map_err(Error::DeserializationError)?;
            let names = grants::table
                .filter(grants::role.eq(role))
                .select(grants::name)
                .order(grants::name)
                .load::<String>(connection)?;
            for name in names {
                rows.push([SqliteBindValue::from(name)])?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
}

fn register_single<Function>(
    connection: &mut SqliteConnection,
    behavior: SqliteFunctionBehavior,
    values: Function,
) where
    Function: Fn() -> QueryResult<Vec<String>> + Send + Sync + core::panic::UnwindSafe + 'static,
{
    let function = SqliteTableFunction::builder("single")
        .column("value")
        .behavior(behavior)
        .implementation(move |_, _, rows| {
            for value in values()? {
                rows.push([SqliteBindValue::from(value)])?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
}

fn texts(connection: &mut SqliteConnection, query: &str) -> QueryResult<Vec<String>> {
    let mut texts = Vec::new();
    for row in connection.load(diesel::sql_query(query))? {
        texts.push(
            row?.get_value::<Text, String, _>(0)
                .map_err(Error::DeserializationError)?,
        );
    }
    Ok(texts)
}

#[diesel_test_helper::test]
fn column_names_with_quote_characters_are_declared_verbatim() {
    let connection = &mut connection();
    let function = SqliteTableFunction::builder("quoted_parameters")
        .column("out`put \"value\"")
        .parameter("in`put")
        .implementation(|_, arguments, rows| {
            let input = arguments
                .get_value::<Text, String, _>(0)
                .map_err(Error::DeserializationError)?;
            rows.push([SqliteBindValue::from(input)])
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
    assert_eq!(
        texts(
            connection,
            "SELECT CAST(\"out`put \"\"value\"\"\" AS TEXT) FROM quoted_parameters('echo')"
        )
        .unwrap(),
        ["echo"]
    );
}

#[diesel_test_helper::test]
fn arguments_bind_through_a_call_or_a_filter() {
    let connection = &mut connection();
    register_grantees(connection, SqliteFunctionBehavior::empty());
    assert_eq!(
        texts(connection, "SELECT name FROM grantees('admin')").unwrap(),
        ["alice", "bob"]
    );
    let guests = grantees::table
        .filter(grantees::role.eq("guest"))
        .select(grantees::name)
        .load::<String>(connection);
    assert_eq!(guests.unwrap(), ["carol"]);
    let rows = grantees::table
        .filter(grantees::role.eq("admin"))
        .order(grantees::name)
        .load::<(String, String)>(connection);
    assert_eq!(
        rows.unwrap(),
        [
            ("alice".to_owned(), "admin".to_owned()),
            ("bob".to_owned(), "admin".to_owned()),
        ]
    );
    assert_eq!(
        texts(connection, "SELECT role FROM grantees('admin')").unwrap(),
        ["admin", "admin"]
    );
}

#[diesel_test_helper::test]
fn a_call_requires_its_declared_argument() {
    let connection = &mut connection();
    register_grantees(connection, SqliteFunctionBehavior::empty());
    let error = texts(connection, "SELECT name FROM grantees()").unwrap_err();
    assert!(error.to_string().contains("no query solution"), "{error}");
}

#[diesel_test_helper::test]
fn arguments_may_come_from_an_earlier_from_item() {
    let connection = &mut connection();
    register_grantees(connection, SqliteFunctionBehavior::empty());
    connection
        .batch_execute(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, role TEXT NOT NULL, name TEXT NOT NULL);
             INSERT INTO users (role, name) VALUES ('admin', 'alice'), ('guest', 'carol'), ('missing', 'dave');",
        )
        .unwrap();
    assert_eq!(
        texts(
            connection,
            "SELECT users.name || ':' || grantees.name FROM users, grantees(users.role) \
             WHERE grantees.name <> users.name ORDER BY users.name, grantees.name"
        )
        .unwrap(),
        ["alice:bob"]
    );
    assert_eq!(
        texts(
            connection,
            "SELECT users.name || ':' || coalesce(grantees.name, '-') FROM users \
             LEFT JOIN grantees(users.role) ON grantees.name <> users.name \
             ORDER BY users.name, grantees.name"
        )
        .unwrap(),
        ["alice:bob", "carol:-", "dave:-"]
    );
}

#[diesel_test_helper::test]
fn an_uncorrelated_call_is_an_eq_any_subselect() {
    let connection = &mut connection();
    register_grantees(connection, SqliteFunctionBehavior::empty());
    let admins = grants::table
        .filter(
            grants::name.eq_any(
                grantees::table
                    .filter(grantees::role.eq("admin"))
                    .select(grantees::name),
            ),
        )
        .select(grants::id)
        .order(grants::id)
        .load::<i32>(connection);
    assert_eq!(admins.unwrap(), [1, 2]);
}

#[diesel_test_helper::test]
fn one_function_registers_on_several_connections() {
    let function = SqliteTableFunction::builder("single")
        .column("value")
        .implementation(|_, _, rows| rows.push([SqliteBindValue::from("shared")]))
        .build()
        .unwrap();
    for _ in 0..2 {
        let connection = &mut connection();
        connection.register_table_function(&function).unwrap();
        assert_eq!(
            single::table
                .select(single::value)
                .load::<String>(connection)
                .unwrap(),
            ["shared"]
        );
    }
}

#[diesel_test_helper::test]
fn registering_a_name_again_replaces_the_function_in_cached_statements() {
    let connection = &mut connection();
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        Ok(vec!["first".to_string()])
    });
    let load = |connection: &mut SqliteConnection| {
        single::table
            .select(single::value)
            .load::<String>(connection)
            .unwrap()
    };
    assert_eq!(load(connection), ["first"]);
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        Ok(vec!["second".to_string()])
    });
    assert_eq!(load(connection), ["second"]);
}

#[diesel_test_helper::test]
fn values_keep_their_sql_types() {
    let connection = &mut connection();
    let function = SqliteTableFunction::builder("typed")
        .column("number")
        .column("label")
        .column("payload")
        .column("ratio")
        .implementation(|_, _, rows| {
            rows.push([
                SqliteBindValue::from(7),
                SqliteBindValue::from(Some("seven")),
                SqliteBindValue::from(&[0_u8, 1, 2][..]),
                SqliteBindValue::from(1.5),
            ])?;
            rows.push([
                SqliteBindValue::from(0),
                SqliteBindValue::from(None::<String>),
                SqliteBindValue::from(Vec::new()),
                SqliteBindValue::from(-0.5),
            ])
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
    let rows = typed::table.load::<(i32, Option<String>, Vec<u8>, f64)>(connection);
    assert_eq!(
        rows.unwrap(),
        [
            (7, Some("seven".to_string()), vec![0, 1, 2], 1.5),
            (0, None, Vec::new(), -0.5),
        ]
    );
    assert_eq!(
        texts(
            connection,
            "SELECT typeof(number) || ' ' || typeof(label) || ' ' || typeof(payload) || ' ' || typeof(ratio) FROM typed"
        )
        .unwrap(),
        ["integer text blob real", "integer null blob real"]
    );
}

#[diesel_test_helper::test]
fn errors_fail_the_statement() {
    let connection = &mut connection();
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        Err(Error::QueryBuilderError("no rows today".into()))
    });
    let error = single::table.load::<(String,)>(connection).unwrap_err();
    assert!(error.to_string().contains("no rows today"), "{error}");
}

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
#[diesel_test_helper::test]
fn a_panic_fails_the_statement() {
    let connection = &mut connection();
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        panic!("boom")
    });
    let error = single::table.load::<(String,)>(connection).unwrap_err();
    assert!(error.to_string().contains("`single` panicked"), "{error}");
    let name = grants::table
        .find(1)
        .select(grants::name)
        .first::<String>(connection);
    assert_eq!(name, Ok("alice".to_string()));
}

#[diesel_test_helper::test]
fn a_function_needs_an_implementation() {
    let error = SqliteTableFunction::builder("single")
        .column("value")
        .build()
        .unwrap_err();
    assert!(
        error.to_string().contains("has no implementation"),
        "{error}"
    );
}

#[diesel_test_helper::test]
fn a_function_rejects_deterministic_behavior() {
    let error = SqliteTableFunction::builder("single")
        .column("value")
        .behavior(SqliteFunctionBehavior::DETERMINISTIC)
        .implementation(|_, _, _| Ok(()))
        .build()
        .unwrap_err();
    assert!(error.to_string().contains("DETERMINISTIC"), "{error}");
}

#[diesel_test_helper::test]
fn a_function_needs_a_column() {
    let error = SqliteTableFunction::builder("empty")
        .parameter("role")
        .implementation(|_, _, _| Ok(()))
        .build()
        .unwrap_err();
    assert!(error.to_string().contains("at least one column"), "{error}");
}

#[diesel_test_helper::test]
fn parameter_and_column_names_collide_case_insensitively() {
    for parameter in ["role", "ROLE"] {
        let error = SqliteTableFunction::builder("clashing")
            .column("role")
            .parameter(parameter)
            .implementation(|_, _, _| Ok(()))
            .build()
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("duplicate column `{parameter}`")),
            "{error}"
        );
    }
}

#[diesel_test_helper::test]
fn behavior_controls_use_from_views_with_an_untrusted_schema() {
    let connection = &mut connection();
    connection.set_trusted_schema(false).unwrap();
    register_grantees(connection, SqliteFunctionBehavior::INNOCUOUS);
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        Ok(vec!["hidden".to_string()])
    });
    connection
        .batch_execute(
            "CREATE VIEW admins AS SELECT name FROM grantees('admin');
             CREATE VIEW untrusted_view AS SELECT value FROM single;",
        )
        .unwrap();
    assert_eq!(
        texts(connection, "SELECT name FROM admins").unwrap(),
        ["alice", "bob"]
    );
    let error = texts(connection, "SELECT value FROM untrusted_view").unwrap_err();
    assert!(
        error.to_string().contains("unsafe use of virtual table"),
        "{error}"
    );
}

#[diesel_test_helper::test]
fn default_behavior_is_neither_innocuous_nor_directonly() {
    let connection = &mut connection();
    register_single(connection, SqliteFunctionBehavior::empty(), || {
        Ok(vec!["visible".to_string()])
    });
    connection.set_trusted_schema(true).unwrap();
    connection
        .batch_execute("CREATE VIEW default_view AS SELECT value FROM single")
        .unwrap();
    assert_eq!(
        texts(connection, "SELECT value FROM default_view").unwrap(),
        ["visible"]
    );
    connection.set_trusted_schema(false).unwrap();
    let error = texts(connection, "SELECT value FROM default_view").unwrap_err();
    assert!(
        error.to_string().contains("unsafe use of virtual table"),
        "{error}"
    );
    assert_eq!(
        single::table
            .select(single::value)
            .load::<String>(connection)
            .unwrap(),
        ["visible"]
    );
}

#[diesel_test_helper::test]
fn directonly_refuses_use_from_views() {
    let connection = &mut connection();
    connection.set_trusted_schema(true).unwrap();
    register_grantees(connection, SqliteFunctionBehavior::DIRECTONLY);
    connection
        .batch_execute("CREATE VIEW admins AS SELECT name FROM grantees('admin');")
        .unwrap();
    assert_eq!(
        texts(connection, "SELECT name FROM grantees('admin')").unwrap(),
        ["alice", "bob"]
    );
    let error = texts(connection, "SELECT name FROM admins").unwrap_err();
    assert!(
        error.to_string().contains("unsafe use of virtual table"),
        "{error}"
    );
}

#[diesel_test_helper::test]
fn a_trigger_program_reads_what_it_wrote_through_the_function() {
    let connection = &mut connection();
    register_grantees(connection, SqliteFunctionBehavior::INNOCUOUS);
    connection
        .batch_execute(
            "CREATE TABLE requests (role TEXT NOT NULL, name TEXT NOT NULL);
             CREATE TABLE audit (name TEXT NOT NULL);
             CREATE TRIGGER grant_request AFTER INSERT ON requests BEGIN
                 INSERT INTO grants (role, name) VALUES (NEW.role, NEW.name);
                 INSERT INTO audit (name) SELECT name FROM grantees(NEW.role);
                 INSERT INTO grants (role, name) SELECT NEW.role, name || '+' FROM grantees(NEW.role);
             END;
             INSERT INTO requests (role, name) VALUES ('guest', 'dave');",
        )
        .unwrap();
    assert_eq!(
        texts(connection, "SELECT name FROM audit ORDER BY name").unwrap(),
        ["carol", "dave"]
    );
    assert_eq!(
        texts(
            connection,
            "SELECT name FROM grantees('guest') ORDER BY name"
        )
        .unwrap(),
        ["carol", "carol+", "dave", "dave+"]
    );
}

#[diesel_test_helper::test]
fn a_function_may_call_itself() {
    let connection = &mut connection();
    let function = SqliteTableFunction::builder("countdown")
        .column("value")
        .parameter("start")
        .implementation(|connection, arguments, rows| {
            let start = arguments
                .get_value::<Integer, i32, _>(0)
                .map_err(Error::DeserializationError)?;
            rows.push([SqliteBindValue::from(start)])?;
            if start > 0 {
                let rest = countdown::table
                    .filter(countdown::start.eq(start - 1))
                    .select(countdown::value)
                    .load::<i32>(connection)?;
                for value in rest {
                    rows.push([SqliteBindValue::from(value)])?;
                }
            }
            Ok(())
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
    let values = countdown::table
        .filter(countdown::start.eq(3))
        .select(countdown::value)
        .load::<i32>(connection);
    assert_eq!(values.unwrap(), [3, 2, 1, 0]);
}

#[diesel_test_helper::test]
fn every_row_is_checked_against_the_declared_columns() {
    let connection = &mut connection();
    for invalid_row in [vec![1_i64], vec![1, 2, 3]] {
        let width = invalid_row.len();
        let function = SqliteTableFunction::builder("runtime")
            .column("first")
            .column("second")
            .implementation(move |_, _, rows| {
                rows.push([SqliteBindValue::from(1_i64), SqliteBindValue::from(2_i64)])?;
                rows.push(invalid_row.iter().copied().map(SqliteBindValue::from))
            })
            .build()
            .unwrap();
        connection.register_table_function(&function).unwrap();
        let error = texts(connection, "SELECT first FROM runtime").unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("has {width} values for 2 columns")),
            "{error}"
        );
    }
}

#[diesel_test_helper::test]
fn a_rejected_row_leaves_the_pushed_rows_unchanged() {
    let connection = &mut connection();
    let function = SqliteTableFunction::builder("runtime")
        .column("first")
        .column("second")
        .implementation(|_, _, rows| {
            rows.push([SqliteBindValue::from("a"), SqliteBindValue::from("b")])?;
            assert!(rows.push([SqliteBindValue::from("c")]).is_err());
            rows.push([SqliteBindValue::from("d"), SqliteBindValue::from("e")])
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
    assert_eq!(
        texts(connection, "SELECT first || second FROM runtime").unwrap(),
        ["ab", "de"]
    );
}
