//! SQLite table-valued functions whose columns are only known at run time.

#![cfg(feature = "sqlite")]

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::result::Error;
use diesel::sql_types::Text;
use diesel::sqlite::{
    OwnedSqliteBindValue, Sqlite, SqliteBindValue, SqliteFunctionBehavior, SqliteTableFunction,
};
use diesel_dynamic_schema::dynamic_value::{Any, DynamicRow};
use diesel_dynamic_schema::{table, DynamicSelectClause};

fn every_storage_class() -> Vec<OwnedSqliteBindValue> {
    vec![
        OwnedSqliteBindValue::Null,
        OwnedSqliteBindValue::I64(i64::MIN),
        OwnedSqliteBindValue::F64(0.5),
        OwnedSqliteBindValue::String("text".into()),
        OwnedSqliteBindValue::Binary(vec![0, 159, 255].into()),
    ]
}

/// Whether both values hold the same storage class and content.
fn same(left: &OwnedSqliteBindValue, right: &OwnedSqliteBindValue) -> bool {
    use OwnedSqliteBindValue::*;
    match (left, right) {
        (Null, Null) => true,
        (I32(left), I32(right)) => left == right,
        (I64(left), I64(right)) => left == right,
        (F64(left), F64(right)) => left == right,
        (String(left), String(right)) => left == right,
        (Binary(left), Binary(right)) => left == right,
        _ => false,
    }
}

#[track_caller]
fn assert_rows(actual: &[DynamicRow<OwnedSqliteBindValue>], expected: &[&[OwnedSqliteBindValue]]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (actual, expected) in actual.iter().zip(*expected) {
            assert!(same(actual, expected), "{:?} != {:?}", actual, expected);
        }
    }
}

/// Registers `name`, answering each call with the rows of `body`, which reads each argument as `?k`.
fn register_query(
    connection: &mut SqliteConnection,
    name: &str,
    columns: &[&str],
    parameters: &[&str],
    body: &'static str,
) {
    let builder = columns
        .iter()
        .fold(SqliteTableFunction::builder(name), |builder, column| {
            builder.column(*column)
        });
    let function = parameters
        .iter()
        .fold(builder, |builder, parameter| builder.parameter(*parameter))
        .behavior(SqliteFunctionBehavior::INNOCUOUS)
        .implementation(move |connection, arguments, rows| {
            let arguments = DynamicRow::<OwnedSqliteBindValue>::from_row(arguments)
                .map_err(Error::DeserializationError)?;
            let query = arguments.iter().fold(
                diesel::sql_query(body).into_boxed::<Sqlite>(),
                |query, argument| argument.bind_to(query),
            );
            for row in query.load::<DynamicRow<OwnedSqliteBindValue>>(connection)? {
                rows.push(row.into_iter().map(SqliteBindValue::from))?;
            }
            Ok(())
        })
        .build()
        .unwrap();
    connection.register_table_function(&function).unwrap();
}

#[test]
fn every_storage_class_round_trips_through_a_function() {
    let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    register_query(
        connection,
        "identity",
        &["value"],
        &["argument"],
        "SELECT ?1",
    );
    for value in every_storage_class() {
        let rows = value
            .bind_to(
                diesel::sql_query("SELECT typeof(value), value FROM identity(?1)").into_boxed(),
            )
            .load::<DynamicRow<OwnedSqliteBindValue>>(connection)
            .unwrap();
        let storage_class = match value {
            OwnedSqliteBindValue::Null => "null",
            OwnedSqliteBindValue::I32(_) | OwnedSqliteBindValue::I64(_) => "integer",
            OwnedSqliteBindValue::F64(_) => "real",
            OwnedSqliteBindValue::String(_) => "text",
            OwnedSqliteBindValue::Binary(_) => "blob",
        };
        assert_rows(
            &rows,
            &[&[
                OwnedSqliteBindValue::String(storage_class.into()),
                value.clone(),
            ]],
        );
    }
}

#[test]
fn dynamic_columns_call_the_function_through_the_query_dsl() {
    let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    connection
        .batch_execute(
            "CREATE TABLE grants (role TEXT NOT NULL, name TEXT NOT NULL);
             INSERT INTO grants VALUES ('admin', 'bob'), ('admin', 'alice'), ('guest', 'carol');",
        )
        .unwrap();
    register_query(
        connection,
        "grantees",
        &["name"],
        &["role"],
        "SELECT name FROM grants WHERE role = ?1 ORDER BY name",
    );

    let grantees = table("grantees");
    let mut select = DynamicSelectClause::new();
    select.add_field(grantees.column::<Any, _>("name"));
    let admins = grantees
        .filter(grantees.column::<Text, _>("role").eq("admin"))
        .select(select)
        .load::<DynamicRow<OwnedSqliteBindValue>>(connection)
        .unwrap();

    assert_rows(
        &admins,
        &[
            &[OwnedSqliteBindValue::String("alice".into())],
            &[OwnedSqliteBindValue::String("bob".into())],
        ],
    );
}

#[test]
fn a_row_holds_every_storage_class_at_once() {
    let connection = &mut SqliteConnection::establish(":memory:").unwrap();
    register_query(
        connection,
        "mixed",
        &["null", "integer", "real", "text", "blob"],
        &[],
        "SELECT NULL, -9223372036854775808, 0.5, 'text', x'009fff'",
    );
    let rows = diesel::sql_query("SELECT * FROM mixed")
        .load::<DynamicRow<OwnedSqliteBindValue>>(connection)
        .unwrap();
    assert_rows(&rows, &[&every_storage_class()]);
}
