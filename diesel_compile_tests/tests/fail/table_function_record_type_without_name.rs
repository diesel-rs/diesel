extern crate diesel;

use diesel::dsl::{null_of, sql};
use diesel::pg::table_functions::{jsonb_populate_recordset, jsonb_to_recordset};
use diesel::prelude::*;
use diesel::sql_types::Jsonb;

#[derive(diesel::sql_types::SqlType)]
#[diesel(postgres_type(oid = 23, array_oid = 1007))]
pub struct UnnamedInteger;

diesel::view! {
    use super::UnnamedInteger;
    records {
        number -> UnnamedInteger,
    }
}

fn unnamed_type(connection: &mut PgConnection) {
    let query = jsonb_to_recordset::<records::view, _, _>(sql::<Jsonb>("'[]'::jsonb"))
        .select(records::number);
    let _ = query.execute(connection); //~ ERROR: has no PostgreSQL type name
}

fn unnamed_base() {
    let _ = jsonb_populate_recordset::<records::view, _, _, _, _>(
        null_of::<UnnamedInteger>(), //~ ERROR: has no PostgreSQL type name
        sql::<Jsonb>("'[]'::jsonb"),
    );
}

fn main() {}
