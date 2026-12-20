extern crate diesel;

use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::Text;

diesel::view! { records { number -> Integer, } }

#[diesel::declare_sql_function]
extern "SQL" {
    #[query_source(records, column_definitions)]
    fn record_rows(document: Text) -> records::SqlType;
}

fn main() {
    let query = record_rows(sql::<Text>("'[]'")).select(records::number);
    let _ = diesel::debug_query::<diesel::sqlite::Sqlite, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists

    let query = record_rows(sql::<Text>("'[]'")).select(records::number);
    let _ = diesel::debug_query::<diesel::mysql::Mysql, _>(&query).to_string();
    //~^ ERROR: the method `to_string` exists
}
