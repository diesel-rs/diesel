extern crate diesel;

use diesel::dsl::{null_of, sql};
use diesel::prelude::*;
use diesel::query_source::rows_from;
use diesel::sql_types::{Integer, Jsonb, Text};

diesel::view! { numbers { value -> Integer, } }
diesel::view! { records { number -> Integer, } }

#[diesel::declare_sql_function]
extern "SQL" {
    #[query_source(numbers)]
    fn plain_rows(value: Integer) -> numbers::SqlType;
    #[query_source(numbers, base_type)]
    fn base_rows(value: Integer) -> numbers::SqlType;
    #[query_source(records, column_definitions)]
    fn record_rows(document: Text) -> records::SqlType;
}

fn main() {
    let query = plain_rows(1).with_ordinality().select(numbers::value);
    let _ = diesel::debug_query::<diesel::sqlite::Sqlite, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
    let query = record_rows(sql::<Text>("'[]'")).select(records::number);
    let _ = diesel::debug_query::<diesel::sqlite::Sqlite, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
    let rows = rows_from((base_rows(1),));
    let field = rows.member(numbers::value);
    let query = rows.select(field);
    let _ = diesel::debug_query::<diesel::sqlite::Sqlite, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists

    let query = plain_rows(1).with_ordinality().select(numbers::value);
    let _ = diesel::debug_query::<diesel::mysql::Mysql, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
    let query = record_rows(sql::<Text>("'[]'")).select(records::number);
    let _ = diesel::debug_query::<diesel::mysql::Mysql, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
    let rows = rows_from((base_rows(1),));
    let field = rows.member(numbers::value);
    let query = rows.select(field);
    let _ = diesel::debug_query::<diesel::mysql::Mysql, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists

    use diesel::pg::table_functions::jsonb_populate_recordset;
    let query = jsonb_populate_recordset::<records::view, _, _, _, _>(
        null_of::<Integer>(),
        sql::<Jsonb>("'[]'::jsonb"),
    )
    .select(records::number);
    let _ = diesel::debug_query::<diesel::sqlite::Sqlite, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
    let _ = diesel::debug_query::<diesel::mysql::Mysql, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
}
