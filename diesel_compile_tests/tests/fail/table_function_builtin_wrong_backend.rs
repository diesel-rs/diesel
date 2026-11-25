extern crate diesel;

use diesel::pg::table_functions::pg_get_keywords;
use diesel::prelude::*;

fn main() {
    let sqlite_connection = &mut SqliteConnection::establish(":memory:").unwrap();
    pg_get_keywords()
        .select(pg_get_keywords::word)
        .load::<String>(sqlite_connection)
        //~^ ERROR: no valid SQL fragment for the `Sqlite` backend
        .unwrap();
}
